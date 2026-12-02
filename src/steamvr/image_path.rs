//! Select the image transport once per SteamVR connection.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImagePath {
    Texture,
    Raw,
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ImageKind {
    Dashboard,
    Thumbnail,
    Notice,
}

/// One sink owns the handle and borrowed image used by both transport attempts.
#[cfg(any(windows, test))]
pub(crate) trait ImageSink {
    type Error;

    fn texture(&mut self) -> Result<(), Self::Error>;
    fn raw(&mut self) -> Result<(), Self::Error>;
    fn fallback(&mut self, error: Self::Error);
}

/// A session owns this state; opening a new session starts with textures again.
#[cfg(any(windows, test))]
#[derive(Debug)]
pub(crate) struct ImagePaths {
    dashboard: ImagePath,
}

#[cfg(any(windows, test))]
impl Default for ImagePaths {
    fn default() -> Self {
        Self {
            dashboard: ImagePath::Texture,
        }
    }
}

#[cfg(any(windows, test))]
impl ImagePaths {
    pub(crate) fn path(&self, kind: ImageKind) -> ImagePath {
        match kind {
            ImageKind::Dashboard => self.dashboard,
            ImageKind::Thumbnail | ImageKind::Notice => ImagePath::Raw,
        }
    }

    pub(crate) fn send<S: ImageSink>(
        &mut self,
        kind: ImageKind,
        sink: &mut S,
    ) -> Result<ImagePath, S::Error> {
        if self.path(kind) == ImagePath::Raw {
            return sink.raw().map(|()| ImagePath::Raw);
        }
        match sink.texture() {
            Ok(()) => Ok(ImagePath::Texture),
            Err(error) => {
                // Latch before retrying: even a raw error cannot restart textures.
                self.dashboard = ImagePath::Raw;
                sink.fallback(error);
                sink.raw().map(|()| ImagePath::Raw)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Stage {
        OutputDevice,
        Adapter,
        Device,
        Texture,
        SetOverlayTexture,
        DeviceRemoved,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Error {
        Texture(Stage),
        Raw(u8),
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct Image {
        handle: u64,
        width: u32,
        height: u32,
        buffer: usize,
        bytes: Vec<u8>,
    }

    #[derive(Debug, Eq, PartialEq)]
    enum Call {
        Texture(Image),
        Fallback(Error),
        Raw(Image),
    }

    struct Sink<'a> {
        handle: u64,
        width: u32,
        height: u32,
        rgba: &'a [u8],
        texture_error: Option<Stage>,
        raw_error: Option<u8>,
        calls: Vec<Call>,
    }

    impl<'a> Sink<'a> {
        fn new(handle: u64, width: u32, height: u32, rgba: &'a [u8]) -> Self {
            Self {
                handle,
                width,
                height,
                rgba,
                texture_error: None,
                raw_error: None,
                calls: Vec::new(),
            }
        }

        fn image(&self) -> Image {
            Image {
                handle: self.handle,
                width: self.width,
                height: self.height,
                buffer: self.rgba.as_ptr() as usize,
                bytes: self.rgba.to_vec(),
            }
        }
    }

    impl ImageSink for Sink<'_> {
        type Error = Error;

        fn texture(&mut self) -> Result<(), Error> {
            self.calls.push(Call::Texture(self.image()));
            self.texture_error
                .map_or(Ok(()), |stage| Err(Error::Texture(stage)))
        }

        fn raw(&mut self) -> Result<(), Error> {
            self.calls.push(Call::Raw(self.image()));
            self.raw_error.map_or(Ok(()), |code| Err(Error::Raw(code)))
        }

        fn fallback(&mut self, error: Error) {
            self.calls.push(Call::Fallback(error));
        }
    }

    #[test]
    fn a_dashboard_uses_textures_until_a_transport_failure() {
        let mut paths = ImagePaths::default();
        assert_eq!(paths.path(ImageKind::Dashboard), ImagePath::Texture);
        let pixels = [11, 22, 33, 255];
        for handle in [41, 42] {
            let mut sink = Sink::new(handle, 1, 1, &pixels);
            let expected = sink.image();
            assert_eq!(
                paths.send(ImageKind::Dashboard, &mut sink),
                Ok(ImagePath::Texture)
            );
            assert_eq!(sink.calls, [Call::Texture(expected)]);
            assert_eq!(paths.path(ImageKind::Dashboard), ImagePath::Texture);
        }
    }

    #[test]
    fn every_texture_failure_retries_the_exact_image_immediately_and_latches_raw() {
        let first = [11, 22, 33, 255, 44, 55, 66, 255];
        let next = [77, 88, 99, 255];
        for stage in [
            Stage::OutputDevice,
            Stage::Adapter,
            Stage::Device,
            Stage::Texture,
            Stage::SetOverlayTexture,
            Stage::DeviceRemoved,
        ] {
            let mut paths = ImagePaths::default();
            let mut sink = Sink::new(41, 2, 1, &first);
            sink.texture_error = Some(stage);
            let expected = sink.image();
            assert_eq!(
                paths.send(ImageKind::Dashboard, &mut sink),
                Ok(ImagePath::Raw)
            );
            assert_eq!(
                sink.calls,
                [
                    Call::Texture(expected.clone()),
                    Call::Fallback(Error::Texture(stage)),
                    Call::Raw(expected),
                ],
                "{stage:?}"
            );
            assert_eq!(paths.path(ImageKind::Dashboard), ImagePath::Raw);

            // New dimensions, pixels, and an overlay handle cannot reset the session latch.
            let mut later = Sink::new(42, 1, 1, &next);
            later.texture_error = Some(Stage::OutputDevice);
            let expected = later.image();
            assert_eq!(
                paths.send(ImageKind::Dashboard, &mut later),
                Ok(ImagePath::Raw)
            );
            assert_eq!(later.calls, [Call::Raw(expected)]);
        }
    }

    #[test]
    fn a_failed_raw_retry_returns_its_error_and_never_restarts_texture_or_logging() {
        let mut paths = ImagePaths::default();
        let pixels = [11, 22, 33, 255];
        let mut sink = Sink::new(41, 1, 1, &pixels);
        sink.texture_error = Some(Stage::SetOverlayTexture);
        sink.raw_error = Some(7);
        let expected = sink.image();
        assert_eq!(
            paths.send(ImageKind::Dashboard, &mut sink),
            Err(Error::Raw(7))
        );
        assert_eq!(
            sink.calls,
            [
                Call::Texture(expected.clone()),
                Call::Fallback(Error::Texture(Stage::SetOverlayTexture)),
                Call::Raw(expected.clone()),
            ]
        );
        sink.calls.clear();
        sink.raw_error = Some(8);
        assert_eq!(
            paths.send(ImageKind::Dashboard, &mut sink),
            Err(Error::Raw(8))
        );
        assert_eq!(sink.calls, [Call::Raw(expected.clone())]);
        sink.calls.clear();
        sink.raw_error = None;
        assert_eq!(
            paths.send(ImageKind::Dashboard, &mut sink),
            Ok(ImagePath::Raw)
        );
        assert_eq!(sink.calls, [Call::Raw(expected)]);
    }

    #[test]
    fn thumbnails_and_notices_always_use_raw_without_changing_the_dashboard_path() {
        let pixels = [11, 22, 33, 255];
        let mut paths = ImagePaths::default();
        for kind in [ImageKind::Thumbnail, ImageKind::Notice] {
            assert_eq!(paths.path(kind), ImagePath::Raw);
            let mut sink = Sink::new(41, 1, 1, &pixels);
            sink.texture_error = Some(Stage::Device);
            sink.raw_error = Some(7);
            let expected = sink.image();
            assert_eq!(paths.send(kind, &mut sink), Err(Error::Raw(7)));
            assert_eq!(sink.calls, [Call::Raw(expected.clone())]);
            sink.calls.clear();
            sink.raw_error = None;
            assert_eq!(paths.send(kind, &mut sink), Ok(ImagePath::Raw));
            assert_eq!(sink.calls, [Call::Raw(expected)]);
            assert_eq!(paths.path(ImageKind::Dashboard), ImagePath::Texture);
        }
    }

    #[test]
    fn a_new_connection_retries_texture_while_the_previous_connection_stays_raw() {
        let pixels = [11, 22, 33, 255];
        let mut previous = ImagePaths::default();
        let mut sink = Sink::new(41, 1, 1, &pixels);
        sink.texture_error = Some(Stage::DeviceRemoved);
        assert_eq!(
            previous.send(ImageKind::Dashboard, &mut sink),
            Ok(ImagePath::Raw)
        );

        let mut next = ImagePaths::default();
        let mut sink = Sink::new(42, 1, 1, &pixels);
        let expected = sink.image();
        assert_eq!(
            next.send(ImageKind::Dashboard, &mut sink),
            Ok(ImagePath::Texture)
        );
        assert_eq!(sink.calls, [Call::Texture(expected)]);
        assert_eq!(previous.path(ImageKind::Dashboard), ImagePath::Raw);
        assert_eq!(next.path(ImageKind::Dashboard), ImagePath::Texture);
    }
}
