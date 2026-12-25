//! Where the central directory of a ZIP lies, from its end records, ZIP64 included.

use std::io::{Read, Seek, SeekFrom};

use super::archive::{ArchiveError, field_u16, field_u32, field_u64, malformed, resource};

#[derive(Debug, Clone, Copy)]
pub(super) struct CentralDirectory {
    pub(super) entry_count: usize,
    pub(super) offset: u64,
    pub(super) size: u64,
}

const END_LENGTH: u64 = 22;
const LOCATOR_LENGTH: u64 = 20;
const ZIP64_END_LENGTH: u64 = 56;

/// Finds the directory and refuses one that does not reach exactly to its end record.
pub(super) fn locate<R: Read + Seek>(
    reader: &mut R,
    maximum: usize,
) -> Result<CentralDirectory, ArchiveError> {
    let length = reader
        .seek(SeekFrom::End(0))
        .map_err(|_| malformed("archive_length"))?;
    let tail_length = length.min(END_LENGTH + u64::from(u16::MAX));
    let tail_start = length - tail_length;
    let tail = read_at(reader, tail_start, tail_length)?;
    let position = end_record(&tail).ok_or_else(|| malformed("eocd_missing"))?;
    let end = tail
        .get(position..)
        .ok_or_else(|| malformed("eocd_missing"))?;
    let end_at = tail_start
        .checked_add(u64::try_from(position).map_err(|_| malformed("eocd_position"))?)
        .ok_or_else(|| malformed("eocd_position"))?;

    let entries = field_u16(end, 10, "eocd_count")?;
    if field_u16(end, 4, "eocd_disk")? != 0
        || field_u16(end, 6, "eocd_disk")? != 0
        || field_u16(end, 8, "eocd_count")? != entries
    {
        return Err(malformed("multi_disk"));
    }
    let size = field_u32(end, 12, "eocd_directory_size")?;
    let offset = field_u32(end, 16, "eocd_directory_offset")?;
    let (count, size, offset, directory_end) = match zip64_end(reader, end_at)? {
        Some(wide) => {
            // The short record either says the same or defers to the wide one.
            if (entries != u16::MAX && u64::from(entries) != wide.entries)
                || (size != u32::MAX && u64::from(size) != wide.size)
                || (offset != u32::MAX && u64::from(offset) != wide.offset)
            {
                return Err(malformed("zip64_disagrees"));
            }
            (wide.entries, wide.size, wide.offset, wide.at)
        }
        None if entries == u16::MAX => return Err(resource("zip64_entry_count")),
        None if size == u32::MAX || offset == u32::MAX => {
            return Err(resource("zip64_directory"));
        }
        None => (
            u64::from(entries),
            u64::from(size),
            u64::from(offset),
            end_at,
        ),
    };
    let entry_count = usize::try_from(count)
        .ok()
        .filter(|count| *count <= maximum)
        .ok_or_else(|| resource("entry_count"))?;
    if offset.checked_add(size) != Some(directory_end) {
        return Err(malformed("central_directory_bounds"));
    }
    Ok(CentralDirectory {
        entry_count,
        offset,
        size,
    })
}

/// The last end record whose comment reaches exactly to the end of the file.
fn end_record(tail: &[u8]) -> Option<usize> {
    tail.windows(4)
        .enumerate()
        .rev()
        .filter(|(_, window)| *window == b"PK\x05\x06")
        .find_map(|(position, _)| {
            let record = tail.get(position..)?;
            let comment = field_u16(record, 20, "eocd_comment").ok()?;
            (record.len() == 22 + usize::from(comment)).then_some(position)
        })
}

struct Zip64End {
    at: u64,
    entries: u64,
    size: u64,
    offset: u64,
}

/// Reads the ZIP64 end record when its locator stands before the end record.
fn zip64_end<R: Read + Seek>(
    reader: &mut R,
    end_at: u64,
) -> Result<Option<Zip64End>, ArchiveError> {
    let Some(locator_at) = end_at.checked_sub(LOCATOR_LENGTH) else {
        return Ok(None);
    };
    let locator = read_at(reader, locator_at, LOCATOR_LENGTH)?;
    if !locator.starts_with(b"PK\x06\x07") {
        return Ok(None);
    }
    let at = field_u64(&locator, 8, "zip64_locator")?;
    if field_u32(&locator, 4, "zip64_locator")? != 0
        || field_u32(&locator, 16, "zip64_locator")? > 1
    {
        return Err(malformed("multi_disk"));
    }
    // An extension of the record is unknown data between two checked places, so it is refused.
    if at.checked_add(ZIP64_END_LENGTH) != Some(locator_at) {
        return Err(malformed("zip64_locator"));
    }
    let record = read_at(reader, at, ZIP64_END_LENGTH)?;
    if !record.starts_with(b"PK\x06\x06") || field_u64(&record, 4, "zip64_end")? != 44 {
        return Err(malformed("zip64_end"));
    }
    let entries = field_u64(&record, 32, "zip64_end")?;
    if field_u32(&record, 16, "zip64_end")? != 0
        || field_u32(&record, 20, "zip64_end")? != 0
        || field_u64(&record, 24, "zip64_end")? != entries
    {
        return Err(malformed("multi_disk"));
    }
    Ok(Some(Zip64End {
        at,
        entries,
        size: field_u64(&record, 40, "zip64_end")?,
        offset: field_u64(&record, 48, "zip64_end")?,
    }))
}

/// The offset of a local header that the ZIP64 field of a central header holds. The sizes stand
/// before it, each only when its short field defers to it.
pub(super) fn wide_local_offset(central: &[u8], extra: &[u8]) -> Result<u64, ArchiveError> {
    let mut rest = extra;
    while !rest.is_empty() {
        let kind = field_u16(rest, 0, "central_extra")?;
        let length = usize::from(field_u16(rest, 2, "central_extra")?);
        let body = rest
            .get(4..4 + length)
            .ok_or_else(|| malformed("central_extra"))?;
        if kind == 1 {
            let mut at = 0;
            for size_field in [24, 20] {
                if field_u32(central, size_field, "central_size")? == u32::MAX {
                    at += 8;
                }
            }
            return field_u64(body, at, "zip64_local_offset");
        }
        rest = rest
            .get(4 + length..)
            .ok_or_else(|| malformed("central_extra"))?;
    }
    Err(malformed("zip64_local_offset"))
}

fn read_at<R: Read + Seek>(reader: &mut R, at: u64, length: u64) -> Result<Vec<u8>, ArchiveError> {
    reader
        .seek(SeekFrom::Start(at))
        .map_err(|_| malformed("eocd_seek"))?;
    let mut bytes = vec![0; usize::try_from(length).map_err(|_| malformed("eocd_size"))?];
    reader
        .read_exact(&mut bytes)
        .map_err(|_| malformed("eocd_read"))?;
    Ok(bytes)
}
