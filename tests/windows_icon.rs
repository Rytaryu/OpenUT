//! Check the icon in the linked executable without loading or starting it.
//!
//! Format references: Microsoft's PE/COFF specification, Resource Directory
//! Table section, and "The format of icon resources" (2012-07-20).

#[derive(Clone, Copy)]
struct Section {
    rva: u32,
    raw_offset: u32,
    raw_size: u32,
}

struct Image<'a> {
    bytes: &'a [u8],
    sections: Vec<Section>,
    resources: &'a [u8],
}

fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn rva_bytes<'a>(bytes: &'a [u8], sections: &[Section], rva: u32, size: u32) -> Option<&'a [u8]> {
    for section in sections {
        let Some(relative) = rva.checked_sub(section.rva) else {
            continue;
        };
        if relative.checked_add(size)? <= section.raw_size {
            let offset = section.raw_offset.checked_add(relative)? as usize;
            return bytes.get(offset..offset.checked_add(size as usize)?);
        }
    }
    None
}

impl<'a> Image<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        if bytes.get(..2)? != b"MZ" {
            return None;
        }
        let pe = dword(bytes, 0x3c)? as usize;
        if bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let coff = pe.checked_add(4)?;
        let count = usize::from(word(bytes, coff.checked_add(2)?)?);
        if count == 0 || count > 96 {
            return None;
        }
        let optional_size = usize::from(word(bytes, coff.checked_add(16)?)?);
        let optional = coff.checked_add(20)?;
        let optional = bytes.get(optional..optional.checked_add(optional_size)?)?;
        let directories = match word(optional, 0)? {
            0x10b => 96,
            0x20b => 112,
            _ => return None,
        };
        if dword(optional, directories - 4)? < 3 {
            return None;
        }
        let resource_rva = dword(optional, directories + 16)?;
        let resource_size = dword(optional, directories + 20)?;
        let section_table = coff.checked_add(20)?.checked_add(optional_size)?;
        let mut sections = Vec::with_capacity(count);
        for index in 0..count {
            let offset = section_table.checked_add(index.checked_mul(40)?)?;
            let section = bytes.get(offset..offset.checked_add(40)?)?;
            sections.push(Section {
                rva: dword(section, 12)?,
                raw_offset: dword(section, 20)?,
                raw_size: dword(section, 16)?,
            });
        }
        let resources = rva_bytes(bytes, &sections, resource_rva, resource_size)?;
        Some(Self {
            bytes,
            sections,
            resources,
        })
    }

    /// Resource trees have exactly three levels: type, name, and language.
    fn resource(&self, kind: u16, id: u16) -> Option<&'a [u8]> {
        let type_directory = self.child(0, Some(kind), true)?;
        let name_directory = self.child(type_directory, Some(id), true)?;
        let data = self.child(name_directory, None, false)?;
        let rva = dword(self.resources, data)?;
        let size = dword(self.resources, data.checked_add(4)?)?;
        rva_bytes(self.bytes, &self.sections, rva, size)
    }

    fn child(&self, directory: usize, id: Option<u16>, subdirectory: bool) -> Option<usize> {
        let named = usize::from(word(self.resources, directory.checked_add(12)?)?);
        let numbered = usize::from(word(self.resources, directory.checked_add(14)?)?);
        let entries = directory.checked_add(16)?;
        for index in named..named.checked_add(numbered)? {
            let entry = entries.checked_add(index.checked_mul(8)?)?;
            let name = dword(self.resources, entry)?;
            if id.is_some_and(|id| name != u32::from(id)) {
                continue;
            }
            let offset = dword(self.resources, entry.checked_add(4)?)?;
            if (offset & 0x8000_0000 != 0) != subdirectory {
                return None;
            }
            return Some((offset & 0x7fff_ffff) as usize);
        }
        None
    }
}

fn matches_ico(image: &Image<'_>, ico: &[u8]) -> Option<bool> {
    if word(ico, 0)? != 0 || word(ico, 2)? != 1 {
        return Some(false);
    }
    let count = usize::from(word(ico, 4)?);
    let group = image.resource(14, 1)?;
    if group.get(..6)? != ico.get(..6)? || group.len() != 6 + count * 14 {
        return Some(false);
    }
    for index in 0..count {
        let source = ico.get(6 + index * 16..6 + (index + 1) * 16)?;
        let entry = group.get(6 + index * 14..6 + (index + 1) * 14)?;
        if entry.get(..12)? != source.get(..12)? {
            return Some(false);
        }
        let size = dword(source, 8)? as usize;
        let offset = dword(source, 12)? as usize;
        let pixels = ico.get(offset..offset.checked_add(size)?)?;
        if image.resource(3, word(entry, 12)?)? != pixels {
            return Some(false);
        }
    }
    Some(true)
}

#[cfg(windows)]
#[test]
fn built_executable_contains_all_fourteen_original_icon_images() {
    let executable =
        std::fs::read(env!("CARGO_BIN_EXE_openut")).expect("read the linked OpenUT executable");
    let image = Image::parse(&executable).expect("valid Windows PE resource table");
    let ico = include_bytes!("../docs/design/ui/icons/openut.ico");
    assert_eq!(word(ico, 4), Some(14));
    let sizes: Vec<_> = (0..14)
        .map(|index| {
            let width = ico[6 + index * 16];
            if width == 0 { 256 } else { u16::from(width) }
        })
        .collect();
    assert_eq!(
        sizes,
        [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256]
    );
    assert_eq!(matches_ico(&image, ico), Some(true));
}

fn put_word(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_dword(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// A minimal PE fixture uses nonidentical RVA/file offsets, so a mistaken raw
/// offset calculation cannot accidentally pass the resource assertions.
fn fixture(pe32_plus: bool) -> (Vec<u8>, Vec<u8>) {
    let mut bytes = vec![0; 0x500];
    bytes[..2].copy_from_slice(b"MZ");
    put_dword(&mut bytes, 0x3c, 0x80);
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    put_word(&mut bytes, 0x86, 1);
    let optional_size = if pe32_plus { 240 } else { 224 };
    put_word(&mut bytes, 0x94, optional_size);
    put_word(&mut bytes, 0x98, if pe32_plus { 0x20b } else { 0x10b });
    let directories = 0x98 + if pe32_plus { 112 } else { 96 };
    put_dword(&mut bytes, directories - 4, 16);
    put_dword(&mut bytes, directories + 16, 0x3000);
    put_dword(&mut bytes, directories + 20, 0x100);
    let section = 0x98 + usize::from(optional_size);
    bytes[section..section + 5].copy_from_slice(b".rsrc");
    put_dword(&mut bytes, section + 8, 0x100);
    put_dword(&mut bytes, section + 12, 0x3000);
    put_dword(&mut bytes, section + 16, 0x100);
    put_dword(&mut bytes, section + 20, 0x400);

    let resources = &mut bytes[0x400..];
    put_word(resources, 14, 2);
    for (entry, kind, destination) in [(16, 3, 32), (24, 14, 80)] {
        put_dword(resources, entry, kind);
        put_dword(resources, entry + 4, 0x8000_0000 | destination);
    }
    for (directory, destination) in [(32, 56), (80, 104)] {
        put_word(resources, directory + 14, 1);
        put_dword(resources, directory + 16, 1);
        put_dword(resources, directory + 20, 0x8000_0000 | destination);
    }
    for (directory, destination) in [(56, 128), (104, 144)] {
        put_word(resources, directory + 14, 1);
        put_dword(resources, directory + 16, 0);
        put_dword(resources, directory + 20, destination);
    }
    put_dword(resources, 128, 0x30c0);
    put_dword(resources, 132, 4);
    put_dword(resources, 144, 0x30d0);
    put_dword(resources, 148, 20);
    resources[192..196].copy_from_slice(b"icon");
    let mut ico = vec![0; 26];
    put_word(&mut ico, 2, 1);
    put_word(&mut ico, 4, 1);
    ico[6] = 16;
    ico[7] = 16;
    put_word(&mut ico, 10, 1);
    put_word(&mut ico, 12, 32);
    put_dword(&mut ico, 14, 4);
    put_dword(&mut ico, 18, 22);
    ico[22..].copy_from_slice(b"icon");
    resources[208..214].copy_from_slice(&ico[..6]);
    resources[214..226].copy_from_slice(&ico[6..18]);
    put_word(resources, 226, 1);
    (bytes, ico)
}

#[test]
fn resource_reader_checks_pe32_and_pe32_plus_images_and_payload_identity() {
    for pe32_plus in [false, true] {
        let (mut executable, ico) = fixture(pe32_plus);
        assert_eq!(
            matches_ico(&Image::parse(&executable).unwrap(), &ico),
            Some(true)
        );
        executable[0x4c0] ^= 1;
        assert_eq!(
            matches_ico(&Image::parse(&executable).unwrap(), &ico),
            Some(false)
        );
    }
}

#[test]
fn missing_resource_ids_truncation_and_out_of_range_data_do_not_pass() {
    let (executable, ico) = fixture(true);
    assert!(Image::parse(&executable[..0x450]).is_none());
    let mut missing_group = executable.clone();
    put_dword(&mut missing_group, 0x418, 15);
    assert_eq!(
        matches_ico(&Image::parse(&missing_group).unwrap(), &ico),
        None
    );
    let mut bad_payload = executable.clone();
    put_dword(&mut bad_payload, 0x480, 0xffff_ffff);
    assert_eq!(
        matches_ico(&Image::parse(&bad_payload).unwrap(), &ico),
        None
    );
    let mut truncated_group = executable;
    put_dword(&mut truncated_group, 0x494, 19);
    assert_eq!(
        matches_ico(&Image::parse(&truncated_group).unwrap(), &ico),
        Some(false)
    );
}
