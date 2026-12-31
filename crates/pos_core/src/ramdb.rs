//! Keeps a SQLite database in RAM and remembers which parts of it changed since the last save, so a
//! save can write those parts only. SQLite reads and writes through a small VFS defined here; nothing
//! in this file touches the disk.
use crate::error::{PosError, PosResult};
use rusqlite::{ffi, Connection, OpenFlags};
use std::collections::{BTreeSet, HashMap};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

/// Changes are tracked and saved in blocks of this size, whatever page size SQLite uses.
pub const BLOCK: usize = 4096;
/// RAM is taken in pieces this big. One large piece is often not available on a 32-bit PC.
const CHUNK: usize = 64 * BLOCK;
const VFS_NAME: &str = "tilvo-ram";

/// The bytes of one database.
#[derive(Default)]
pub struct Store {
    chunks: Vec<Vec<u8>>,
    len: usize,
    dirty: BTreeSet<u32>,
    /// True if the data file holds everything here except the `dirty` blocks.
    pub synced: bool,
}

impl Store {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn block_count(&self) -> u32 {
        ((self.len + BLOCK - 1) / BLOCK) as u32
    }

    /// Changed blocks that still exist.
    pub fn dirty_blocks(&self) -> Vec<u32> {
        self.dirty.range(..self.block_count()).copied().collect()
    }

    pub fn has_changes(&self) -> bool {
        !self.dirty.is_empty()
    }

    pub fn mark_saved(&mut self) {
        self.dirty.clear();
        self.synced = true;
    }

    /// A whole block. Bytes after the end of the database are zero.
    pub fn block(&self, no: u32) -> Option<&[u8]> {
        let at = no as usize * BLOCK;
        self.chunks.get(at / CHUNK)?.get(at % CHUNK..at % CHUNK + BLOCK)
    }

    /// Grows with zeros or cuts off. False if there is not enough RAM.
    pub fn resize(&mut self, len: usize) -> bool {
        let need = (len + CHUNK - 1) / CHUNK;
        while self.chunks.len() < need {
            let mut chunk: Vec<u8> = Vec::new();
            if self.chunks.try_reserve(1).is_err() || chunk.try_reserve_exact(CHUNK).is_err() {
                return false;
            }
            chunk.resize(CHUNK, 0);
            self.chunks.push(chunk);
        }
        self.chunks.truncate(need);
        if len < self.len && len % CHUNK != 0 {
            if let Some(last) = self.chunks.last_mut() {
                last[len % CHUNK..].fill(0);
            }
            // The block that was cut must be saved with its new zeros.
            self.dirty.insert((len / BLOCK) as u32);
        }
        self.len = len;
        true
    }

    /// Copies into `buf` and returns how many bytes there were.
    pub fn read(&self, mut at: usize, buf: &mut [u8]) -> usize {
        let total = buf.len().min(self.len.saturating_sub(at));
        let mut done = 0;
        while done < total {
            let from = at % CHUNK;
            let n = (CHUNK - from).min(total - done);
            buf[done..done + n].copy_from_slice(&self.chunks[at / CHUNK][from..from + n]);
            done += n;
            at += n;
        }
        total
    }

    /// False if there is not enough RAM.
    pub fn write(&mut self, mut at: usize, mut data: &[u8]) -> bool {
        if data.is_empty() {
            return true;
        }
        let Some(end) = at.checked_add(data.len()) else {
            return false;
        };
        let old_len = self.len;
        if end > old_len && !self.resize(end) {
            return false;
        }
        if self.synced {
            // Blocks skipped over by growing are new as well.
            let first = at.min(old_len) / BLOCK;
            self.dirty.extend(first as u32..=((end - 1) / BLOCK) as u32);
        }
        while !data.is_empty() {
            let from = at % CHUNK;
            let n = (CHUNK - from).min(data.len());
            self.chunks[at / CHUNK][from..from + n].copy_from_slice(&data[..n]);
            data = &data[n..];
            at += n;
        }
        true
    }
}

type Shared = Arc<Mutex<Store>>;

fn open_stores() -> MutexGuard<'static, HashMap<String, Weak<Mutex<Store>>>> {
    static STORES: OnceLock<Mutex<HashMap<String, Weak<Mutex<Store>>>>> = OnceLock::new();
    STORES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

pub fn guard(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

/// Opens a connection on `store`.
pub fn connect(mut store: Store) -> PosResult<Connection> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    register_vfs()?;
    // A file that was once in WAL mode says so in its header. There is no WAL here.
    let mut mode = [0u8; 2];
    if store.read(18, &mut mode) == 2 && mode == [2, 2] {
        store.write(18, &[1, 1]);
    }
    let name = format!("tilvo-ram-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let shared: Shared = Arc::new(Mutex::new(store));
    {
        let mut all = open_stores();
        all.retain(|_, s| s.strong_count() > 0);
        all.insert(name.clone(), Arc::downgrade(&shared));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags_and_vfs(&name, flags, VFS_NAME)?;
    // Everything SQLite needs on the side stays in RAM too, so nothing readable reaches the disk.
    conn.execute_batch(
        "PRAGMA temp_store = MEMORY; PRAGMA locking_mode = EXCLUSIVE; PRAGMA journal_mode = MEMORY;
         PRAGMA synchronous = OFF; PRAGMA cache_size = -8000; PRAGMA foreign_keys = ON;",
    )?;
    Ok(conn)
}

/// The store behind a connection made by `connect`.
pub fn store_of(conn: &Connection) -> Option<Shared> {
    open_stores().get(conn.path()?)?.upgrade()
}

// ---------------------------------------------------------------------------------------------
// SQLite VFS. No function here may panic: that must not cross into C.
// ---------------------------------------------------------------------------------------------

#[repr(C)]
struct RamFile {
    base: ffi::sqlite3_file,
    store: *const Mutex<Store>,
}

static IO: ffi::sqlite3_io_methods = ffi::sqlite3_io_methods {
    iVersion: 1,
    xClose: Some(x_close),
    xRead: Some(x_read),
    xWrite: Some(x_write),
    xTruncate: Some(x_truncate),
    xSync: Some(x_sync),
    xFileSize: Some(x_file_size),
    xLock: Some(x_lock),
    xUnlock: Some(x_lock),
    xCheckReservedLock: Some(x_check_reserved_lock),
    xFileControl: Some(x_file_control),
    xSectorSize: Some(x_sector_size),
    xDeviceCharacteristics: Some(x_device),
    xShmMap: None,
    xShmLock: None,
    xShmBarrier: None,
    xShmUnmap: None,
    xFetch: None,
    xUnfetch: None,
};

/// SAFETY: `f` is a file that `x_open` filled in and `x_close` has not closed yet.
unsafe fn store_at<'a>(f: *mut ffi::sqlite3_file) -> MutexGuard<'a, Store> {
    guard(&*(*(f as *mut RamFile)).store)
}

unsafe extern "C" fn x_close(f: *mut ffi::sqlite3_file) -> c_int {
    let file = f as *mut RamFile;
    if !(*file).store.is_null() {
        drop(Arc::from_raw((*file).store));
        (*file).store = std::ptr::null();
    }
    (*file).base.pMethods = std::ptr::null();
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_read(f: *mut ffi::sqlite3_file, out: *mut c_void, n: c_int, at: ffi::sqlite3_int64) -> c_int {
    let (Ok(n), Ok(at)) = (usize::try_from(n), usize::try_from(at)) else {
        return ffi::SQLITE_IOERR_READ;
    };
    let buf = std::slice::from_raw_parts_mut(out as *mut u8, n);
    let got = store_at(f).read(at, buf);
    if got == n {
        return ffi::SQLITE_OK;
    }
    buf[got..].fill(0);
    ffi::SQLITE_IOERR_SHORT_READ
}

unsafe extern "C" fn x_write(f: *mut ffi::sqlite3_file, data: *const c_void, n: c_int, at: ffi::sqlite3_int64) -> c_int {
    let (Ok(n), Ok(at)) = (usize::try_from(n), usize::try_from(at)) else {
        return ffi::SQLITE_IOERR_WRITE;
    };
    if store_at(f).write(at, std::slice::from_raw_parts(data as *const u8, n)) {
        ffi::SQLITE_OK
    } else {
        ffi::SQLITE_FULL
    }
}

unsafe extern "C" fn x_truncate(f: *mut ffi::sqlite3_file, size: ffi::sqlite3_int64) -> c_int {
    match usize::try_from(size) {
        Ok(size) if store_at(f).resize(size) => ffi::SQLITE_OK,
        _ => ffi::SQLITE_IOERR_TRUNCATE,
    }
}

unsafe extern "C" fn x_file_size(f: *mut ffi::sqlite3_file, out: *mut ffi::sqlite3_int64) -> c_int {
    *out = store_at(f).len() as ffi::sqlite3_int64;
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_sync(_: *mut ffi::sqlite3_file, _: c_int) -> c_int {
    ffi::SQLITE_OK
}

/// One connection per store, so there is nothing to lock.
unsafe extern "C" fn x_lock(_: *mut ffi::sqlite3_file, _: c_int) -> c_int {
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_check_reserved_lock(_: *mut ffi::sqlite3_file, out: *mut c_int) -> c_int {
    *out = 0;
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_file_control(_: *mut ffi::sqlite3_file, _: c_int, _: *mut c_void) -> c_int {
    ffi::SQLITE_NOTFOUND
}

unsafe extern "C" fn x_sector_size(_: *mut ffi::sqlite3_file) -> c_int {
    BLOCK as c_int
}

unsafe extern "C" fn x_device(_: *mut ffi::sqlite3_file) -> c_int {
    0
}

unsafe extern "C" fn x_open(
    _: *mut ffi::sqlite3_vfs,
    name: *const c_char,
    f: *mut ffi::sqlite3_file,
    flags: c_int,
    out_flags: *mut c_int,
) -> c_int {
    let file = f as *mut RamFile;
    (*file).base.pMethods = std::ptr::null();
    (*file).store = std::ptr::null();
    // Only the database itself. Journals and temporary tables are set to stay in RAM.
    if name.is_null() || flags & ffi::SQLITE_OPEN_MAIN_DB == 0 {
        return ffi::SQLITE_CANTOPEN;
    }
    let found = CStr::from_ptr(name).to_str().ok().and_then(|n| open_stores().get(n)?.upgrade());
    let Some(store) = found else {
        return ffi::SQLITE_CANTOPEN;
    };
    (*file).store = Arc::into_raw(store);
    (*file).base.pMethods = &IO;
    if !out_flags.is_null() {
        *out_flags = flags;
    }
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_delete(_: *mut ffi::sqlite3_vfs, _: *const c_char, _: c_int) -> c_int {
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_access(_: *mut ffi::sqlite3_vfs, _: *const c_char, _: c_int, out: *mut c_int) -> c_int {
    *out = 0;
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_full_path(_: *mut ffi::sqlite3_vfs, name: *const c_char, n: c_int, out: *mut c_char) -> c_int {
    let bytes = CStr::from_ptr(name).to_bytes_with_nul();
    if bytes.len() > usize::try_from(n).unwrap_or(0) {
        return ffi::SQLITE_CANTOPEN;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, out, bytes.len());
    ffi::SQLITE_OK
}

/// Randomness, sleeping and the clock come from SQLite's normal VFS.
unsafe fn system(vfs: *mut ffi::sqlite3_vfs) -> *mut ffi::sqlite3_vfs {
    (*vfs).pAppData as *mut ffi::sqlite3_vfs
}

unsafe extern "C" fn x_randomness(vfs: *mut ffi::sqlite3_vfs, n: c_int, out: *mut c_char) -> c_int {
    let sys = system(vfs);
    (*sys).xRandomness.map_or(0, |f| f(sys, n, out))
}

unsafe extern "C" fn x_sleep(vfs: *mut ffi::sqlite3_vfs, micros: c_int) -> c_int {
    let sys = system(vfs);
    (*sys).xSleep.map_or(0, |f| f(sys, micros))
}

unsafe extern "C" fn x_current_time(vfs: *mut ffi::sqlite3_vfs, out: *mut f64) -> c_int {
    let sys = system(vfs);
    (*sys).xCurrentTime.map_or(ffi::SQLITE_ERROR, |f| f(sys, out))
}

fn register_vfs() -> PosResult<()> {
    static DONE: OnceLock<c_int> = OnceLock::new();
    let rc = *DONE.get_or_init(|| {
        // SAFETY: the VFS and its name are leaked on purpose: SQLite keeps using them until exit.
        unsafe {
            let rc = ffi::sqlite3_initialize();
            if rc != ffi::SQLITE_OK {
                return rc;
            }
            let sys = ffi::sqlite3_vfs_find(std::ptr::null());
            if sys.is_null() {
                return ffi::SQLITE_ERROR;
            }
            let vfs = Box::new(ffi::sqlite3_vfs {
                iVersion: 1,
                szOsFile: std::mem::size_of::<RamFile>() as c_int,
                mxPathname: 64,
                pNext: std::ptr::null_mut(),
                zName: b"tilvo-ram\0".as_ptr() as *const c_char,
                pAppData: sys as *mut c_void,
                xOpen: Some(x_open),
                xDelete: Some(x_delete),
                xAccess: Some(x_access),
                xFullPathname: Some(x_full_path),
                xDlOpen: None,
                xDlError: None,
                xDlSym: None,
                xDlClose: None,
                xRandomness: Some(x_randomness),
                xSleep: Some(x_sleep),
                xCurrentTime: Some(x_current_time),
                xGetLastError: None,
                xCurrentTimeInt64: None,
                xSetSystemCall: None,
                xGetSystemCall: None,
                xNextSystemCall: None,
            });
            ffi::sqlite3_vfs_register(Box::into_raw(vfs), 0)
        }
    });
    if rc == ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(PosError::Validation(format!("Could not prepare the database engine (code {})", rc)))
    }
}
