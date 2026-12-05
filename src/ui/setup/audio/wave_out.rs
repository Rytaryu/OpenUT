//! The only setup audio code that calls native WinMM.

#![allow(unsafe_code)]

use super::{
    SAMPLE_RATE,
    queue::{self, BUFFER_COUNT, FRAMES, Samples},
};
use std::ptr::null_mut;

use windows_sys::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR,
    WAVERR_STILLPLAYING, waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset,
    waveOutUnprepareHeader, waveOutWrite,
};
use windows_sys::Win32::Media::MMSYSERR_NOERROR;

const HEADER_SIZE: u32 = size_of::<WAVEHDR>() as u32;

struct Packet {
    header: WAVEHDR,
    samples: Samples,
}

struct Buffer {
    packet: *mut Packet,
    prepared: bool,
}

impl Buffer {
    fn new() -> Self {
        Self {
            packet: Box::into_raw(Box::new(Packet {
                header: WAVEHDR::default(),
                samples: [[0; 2]; FRAMES],
            })),
            prepared: false,
        }
    }

    fn ready(&mut self, device: HWAVEOUT) -> Result<bool, ()> {
        if self.prepared {
            // SAFETY: The header and its buffer stay at the original address
            // until WinMM confirms that it has finished accessing them.
            let status = unsafe {
                waveOutUnprepareHeader(device, &raw mut (*self.packet).header, HEADER_SIZE)
            };
            match status {
                MMSYSERR_NOERROR => self.prepared = false,
                WAVERR_STILLPLAYING => return Ok(false),
                _ => return Err(()),
            }
        }
        Ok(true)
    }

    fn submit(&mut self, device: HWAVEOUT, samples: Samples) -> Result<(), ()> {
        // SAFETY: feed only writes a packet that was never prepared or that
        // ready already unprepared. WinMM borrows the boxed memory and neither
        // address will be reused or freed while the packet is prepared.
        unsafe {
            let data = &raw mut (*self.packet).samples;
            data.write(samples);
            let header = &raw mut (*self.packet).header;
            header.write(WAVEHDR {
                lpData: data.cast(),
                dwBufferLength: size_of::<Samples>() as u32,
                ..WAVEHDR::default()
            });
            if waveOutPrepareHeader(device, header, HEADER_SIZE) != MMSYSERR_NOERROR {
                return Err(());
            }
            self.prepared = true;
            if waveOutWrite(device, header, HEADER_SIZE) != MMSYSERR_NOERROR {
                return Err(());
            }
        }
        Ok(())
    }
}

pub(super) struct Device {
    handle: HWAVEOUT,
    buffers: [Buffer; BUFFER_COUNT],
}

impl Device {
    pub(super) fn open() -> Option<Self> {
        let mut handle = null_mut();
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: Both pointers are valid for the call; CALLBACK_NULL does
        // not register a callback or retain any Rust context.
        let status = unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) };
        (status == MMSYSERR_NOERROR).then(|| Self {
            handle,
            buffers: std::array::from_fn(|_| Buffer::new()),
        })
    }

    pub(super) fn idle(&self) -> bool {
        self.buffers.iter().all(|buffer| !buffer.prepared)
    }

    pub(super) fn feed(&mut self, render: impl FnMut() -> Option<Samples>) -> Result<(), ()> {
        queue::feed(
            &mut self.buffers,
            |buffer| buffer.ready(self.handle),
            render,
            |buffer, samples| buffer.submit(self.handle, samples),
        )
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: this thread owns the open handle and its buffers. Attempt
        // reset, but free each packet only after successful unprepare below,
        // including when reset fails and the driver may still use its memory.
        unsafe { waveOutReset(self.handle) };
        for buffer in &mut self.buffers {
            if buffer.ready(self.handle) == Ok(true) {
                // SAFETY: this packet came from Box::into_raw and is no
                // longer prepared. On a driver error leave it allocated.
                unsafe { drop(Box::from_raw(buffer.packet)) };
            }
        }
        // SAFETY: the handle was returned by waveOutOpen and is not shared.
        unsafe { waveOutClose(self.handle) };
    }
}
