//! Reading a volume's whole MFT from the raw volume. Windows only, and only
//! with administrator rights: opening a volume for reading is refused
//! otherwise. Nothing here writes.

use std::ffi::{c_void, OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use super::record::*;
use super::tree::Records;

/// How much of the MFT is read at a time.
const CHUNK: u64 = 8 << 20;

const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;

#[link(name = "kernel32")]
extern "system" {
    fn DeviceIoControl(
        device: *mut c_void,
        code: u32,
        in_buf: *const c_void,
        in_size: u32,
        out_buf: *mut c_void,
        out_size: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn GetFileInformationByHandle(file: *mut c_void, info: *mut [u32; 13]) -> i32;
    fn GetVolumePathNameW(file_name: *const u16, volume_path: *mut u16, len: u32) -> i32;
    fn GetVolumeNameForVolumeMountPointW(
        mount_point: *const u16,
        volume_name: *mut u16,
        len: u32,
    ) -> i32;
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> OsString {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end])
}

/// The device path (`\\?\Volume{…}`, no trailing backslash) of the volume
/// holding `path`.
pub(crate) fn volume_device(path: &Path) -> io::Result<OsString> {
    let p = wide(path.as_os_str());
    let mut mount = vec![0u16; 32_768];
    // SAFETY: NUL-terminated input; the output length is the buffer's.
    if unsafe { GetVolumePathNameW(p.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut name = vec![0u16; 64];
    // SAFETY: `mount` is NUL-terminated by the call above; output sized.
    if unsafe {
        GetVolumeNameForVolumeMountPointW(mount.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut units: Vec<u16> = from_wide(&name).encode_wide().collect();
    if units.last() == Some(&(b'\\' as u16)) {
        units.pop();
    }
    Ok(OsString::from_wide(&units))
}

/// The MFT record number of a directory.
pub(crate) fn record_of(dir: &Path) -> io::Result<usize> {
    Ok(ref_record(file_reference(dir)?) as usize)
}

pub(crate) fn file_reference(dir: &Path) -> io::Result<u64> {
    let f = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)?;
    let mut info = [0u32; 13];
    // SAFETY: valid handle; the array has BY_HANDLE_FILE_INFORMATION's size.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(info[11]) << 32) | u64::from(info[12]))
}

/// Only the two synchronous journal read operations supported by this module.
pub(crate) fn control(
    handle: &File,
    code: u32,
    input: &[u8],
    output: &mut [u8],
) -> io::Result<usize> {
    if !matches!(code, 0x900f4 | 0x900bb) {
        return Err(invalid("unsupported volume query"));
    }
    let mut returned = 0;
    let in_len = u32::try_from(input.len()).map_err(|_| invalid("input size"))?;
    let out_len = u32::try_from(output.len()).map_err(|_| invalid("output size"))?;
    let ptr = if input.is_empty() {
        std::ptr::null()
    } else {
        input.as_ptr().cast()
    };
    // SAFETY: the synchronous call borrows a live handle and disjoint buffers
    // with checked lengths. No overlapped I/O, no retained pointers.
    let ok = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            code,
            ptr,
            in_len,
            output.as_mut_ptr().cast(),
            out_len,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if returned > out_len {
        return Err(invalid("journal response too large"));
    }
    Ok(returned as usize)
}

struct VolumeData {
    cluster: u64,
    record: usize,
    mft_valid: u64,
    mft_start_lcn: u64,
}

/// NTFS's geometry; fails on any other file system.
fn volume_data(vol: &File) -> io::Result<VolumeData> {
    let mut buf = [0u8; 96];
    let mut returned = 0u32;
    // SAFETY: open handle; the output buffer outlives the call and its size
    // is passed.
    let ok = unsafe {
        DeviceIoControl(
            vol.as_raw_handle(),
            FSCTL_GET_NTFS_VOLUME_DATA,
            std::ptr::null(),
            0,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let v = VolumeData {
        cluster: u64::from(u32_at(&buf, 44).unwrap_or(0)),
        record: u32_at(&buf, 48).unwrap_or(0) as usize,
        mft_valid: u64_at(&buf, 56).unwrap_or(0),
        mft_start_lcn: u64_at(&buf, 64).unwrap_or(0),
    };
    if v.cluster == 0 || v.record < 512 || !v.record.is_multiple_of(512) {
        return Err(invalid(format!(
            "unexpected NTFS geometry: cluster {} bytes, record {} bytes",
            v.cluster, v.record
        )));
    }
    Ok(v)
}

fn read_at(vol: &mut File, offset: u64, buf: &mut [u8]) -> io::Result<()> {
    vol.seek(SeekFrom::Start(offset))?;
    vol.read_exact(buf)
}

fn round_up(n: u64, unit: u64) -> u64 {
    n.div_ceil(unit) * unit
}

/// Where byte `pos` of the `$MFT` stream lies on the volume.
fn locate(runs: &[Run], pos: u64, cluster: u64) -> Option<u64> {
    let vcn = pos / cluster;
    let run = runs.iter().find(|r| vcn >= r.vcn && vcn < r.vcn + r.len)?;
    Some((run.lcn? + (vcn - run.vcn)) * cluster + pos % cluster)
}

/// Record `no` of the MFT, through the runs known so far.
fn read_record(vol: &mut File, v: &VolumeData, runs: &[Run], no: u64) -> io::Result<Vec<u8>> {
    let pos = no * v.record as u64;
    let at = locate(runs, pos, v.cluster)
        .ok_or_else(|| invalid(format!("MFT record {no} is not mapped")))?;
    let start = at - at % v.cluster;
    let skip = (at - start) as usize;
    let mut buf = vec![0u8; round_up((skip + v.record) as u64, v.cluster) as usize];
    read_at(vol, start, &mut buf)?;
    let mut rec = buf[skip..skip + v.record].to_vec();
    apply_fixup(&mut rec).map_err(|e| invalid(format!("MFT record {no}: {e:?}")))?;
    Ok(rec)
}

/// The `$MFT`'s own unnamed data extents in `rec`, and its attribute list.
fn data_pieces(
    rec: &[u8],
    pieces: &mut Vec<(u64, Vec<Run>)>,
    data_size: &mut Option<u64>,
) -> io::Result<Option<Vec<ListEntry>>> {
    let h = header(rec).ok_or_else(|| invalid("short $MFT record"))?;
    let mut list = None;
    for a in attributes(rec, &h) {
        if a.kind == ATTR_DATA && a.name_len == 0 && a.non_resident {
            let lowest = a.lowest_vcn().unwrap_or(0);
            if lowest == 0 {
                *data_size = a.data_size();
            }
            let runs = a
                .runlist()
                .and_then(|r| decode_runlist(r, lowest))
                .ok_or_else(|| invalid("bad $MFT data runs"))?;
            pieces.push((lowest, runs));
        }
        if a.kind == ATTR_ATTRIBUTE_LIST {
            if a.non_resident {
                return Err(invalid("the $MFT's attribute list is not resident"));
            }
            list = a.resident_value().map(attribute_list);
        }
    }
    Ok(list)
}

/// Where the `$MFT` stream lives, and its size.
fn mft_layout(vol: &mut File, v: &VolumeData) -> io::Result<(Vec<Run>, u64)> {
    let mut buf = vec![0u8; round_up(v.record as u64, v.cluster) as usize];
    read_at(vol, v.mft_start_lcn * v.cluster, &mut buf)?;
    let rec = &mut buf[..v.record];
    apply_fixup(rec).map_err(|e| invalid(format!("$MFT record 0: {e:?}")))?;
    let mut pieces = Vec::new();
    let mut data_size = None;
    if let Some(list) = data_pieces(rec, &mut pieces, &mut data_size)? {
        // A very fragmented $MFT keeps more extents in extension records.
        for e in list {
            let no = ref_record(e.file_ref);
            if e.kind != ATTR_DATA || e.name_len != 0 || no == 0 {
                continue;
            }
            let mut known: Vec<Run> = pieces.iter().flat_map(|p| p.1.iter().copied()).collect();
            known.sort_by_key(|r| r.vcn);
            let ext = read_record(vol, v, &known, no)?;
            data_pieces(&ext, &mut pieces, &mut data_size)?;
        }
    }
    pieces.sort_by_key(|p| p.0);
    pieces.dedup_by_key(|p| p.0);
    let runs: Vec<Run> = pieces.into_iter().flat_map(|p| p.1).collect();
    let size = data_size.ok_or_else(|| invalid("the $MFT has no size"))?;
    Ok((runs, size))
}

/// The parsed MFT of the volume holding `root`, and `root`'s record number.
pub(crate) struct Volume {
    pub records: Records,
    pub root_rec: usize,
}

pub(crate) fn read(
    root: &Path,
    on_progress: &mut dyn FnMut(u64),
    cancel: Option<&AtomicBool>,
) -> io::Result<Volume> {
    let device = volume_device(root)?;
    let root_rec = record_of(root)?;
    let records = read_device(&device, on_progress, cancel)?;
    Ok(Volume { records, root_rec })
}

/// The parsed MFT of the volume whose device path is `device`
/// (`\\?\Volume{…}`, see [`volume_device`]).
pub(crate) fn read_device(
    device: &OsStr,
    on_progress: &mut dyn FnMut(u64),
    cancel: Option<&AtomicBool>,
) -> io::Result<Records> {
    let mut vol = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(device)?;
    let v = volume_data(&vol)?;
    let (runs, data_size) = mft_layout(&mut vol, &v)?;

    let mft_bytes = data_size.min(v.mft_valid);
    let count = (mft_bytes / v.record as u64) as usize;
    let mut records = Records::new(count);
    let rs = v.record;
    let mut buf: Vec<u8> = Vec::with_capacity(CHUNK as usize + rs);
    let mut next = 0usize;
    let mut queued = 0u64;
    'runs: for r in &runs {
        let lcn = r.lcn.ok_or_else(|| invalid("the $MFT has a sparse run"))?;
        let mut offset = lcn * v.cluster;
        let mut left = r.len * v.cluster;
        while left > 0 {
            if queued >= mft_bytes {
                break 'runs;
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
            }
            let want = left.min(CHUNK).min(round_up(mft_bytes - queued, v.cluster));
            let start = buf.len();
            buf.resize(start + want as usize, 0);
            read_at(&mut vol, offset, &mut buf[start..])?;
            offset += want;
            left -= want;
            queued += want;

            let complete = (buf.len() / rs).min(count - next);
            let p = complete * rs;
            records.parse_chunk(&mut buf[..p], next, rs)?;
            next += complete;
            buf.drain(..p);
            on_progress(next as u64);
        }
    }
    if next < count {
        return Err(invalid(format!("read {next} of {count} MFT records")));
    }
    Ok(records)
}
