//! The encrypted data file.
//!
//! `[magic 8][file id 16][zeros 8]`, then records. A save is one group of records; its last record is
//! marked as such. The first group holds the whole database, each later one only the blocks that
//! changed. A group counts only if it is complete, so a power cut can lose at most the save that was
//! running, which nobody had been told was done.
//!
//! A second copy (`crypto::previous_copy_path`) gets every save right after the live file, in case the
//! live one is damaged.
//!
//! Older app versions wrote the whole database as one piece (`crypto::ENC_MAGIC`). That is still read,
//! and still written for backups of normal size, so an older version can restore them.
//!
//! A backup with a password is either format behind a header that holds its key (`crypto::BK_MAGIC`).
use crate::crypto::{self, KEY_LEN, NONCE_LEN};
use crate::error::{PosError, PosResult};
use crate::ramdb::{Store, BLOCK};
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const MAGIC: &[u8; 8] = b"BPOSENC2";
const ID_LEN: usize = 16;
const FILE_HEADER: usize = 32;

/// `[mark 4][last 1][zeros 3][group 8][number 8][payload length 4][nonce 12][check 8]`
const REC_HEADER: usize = 48;
const REC_MARK: &[u8; 4] = b"TREC";
const TAG_LEN: usize = 16;
/// Payload: `[database length 8][block count 4][block numbers][blocks]`
const PAY_HEADER: usize = 12;
const BLOCKS_PER_REC: usize = 256;
const MAX_PAYLOAD: usize = PAY_HEADER + BLOCKS_PER_REC * (4 + BLOCK);

/// Up to this size a backup is written the way older app versions can read.
const OLD_STYLE_BACKUP_MAX: usize = if cfg!(test) { 4 } else { 128 } * 1024 * 1024;

/// The file is written afresh when the saves added to it take more room than this and more than the
/// database itself.
const MIN_ADDED: u64 = 64 * 1024 * 1024;

/// Where the next save goes in the live file.
#[derive(Clone)]
pub struct Tail {
    id: [u8; ID_LEN],
    /// End of the last complete save.
    end: u64,
    next_group: u64,
    next_number: u64,
    rewrite_at: u64,
    /// The second copy holds the same as the live file.
    copy_ok: bool,
}

impl Tail {
    fn new(id: [u8; ID_LEN], whole: u64, end: u64, next_group: u64, next_number: u64) -> Self {
        Self {
            id,
            end,
            next_group,
            next_number,
            rewrite_at: whole + whole.max(MIN_ADDED),
            copy_ok: false,
        }
    }

    pub fn copy_ok(&self) -> bool {
        self.copy_ok
    }

    pub fn end(&self) -> u64 {
        self.end
    }

    pub fn wants_rewrite(&self) -> bool {
        self.end > self.rewrite_at
    }

    #[cfg(test)]
    pub fn rewrite_now(&mut self) {
        self.rewrite_at = 0;
    }

    /// Called when writing the file afresh did not work. The saves in it are safe, so just try later.
    pub fn postpone_rewrite(&mut self) {
        self.rewrite_at = self.end + MIN_ADDED;
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Damage {
    /// Fail if anything but an unfinished last save is wrong.
    Refuse,
    /// Use every save before the damage.
    KeepReadable,
}

pub struct Loaded {
    pub store: Store,
    /// `None` for a file in the older format, which cannot be added to.
    pub tail: Option<Tail>,
}

fn damaged(what: &str) -> PosError {
    PosError::DataFileDamaged(what.to_string())
}

fn cipher(key: &[u8; KEY_LEN]) -> PosResult<Aes256Gcm> {
    Aes256Gcm::new_from_slice(key).map_err(|e| PosError::Validation(format!("Invalid encryption key: {}", e)))
}

fn random<const N: usize>() -> PosResult<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|e| PosError::Validation(format!("CSPRNG failed: {}", e)))?;
    Ok(b)
}

fn le32(b: &[u8], at: usize) -> u32 {
    let mut x = [0u8; 4];
    x.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(x)
}

fn le64(b: &[u8], at: usize) -> u64 {
    let mut x = [0u8; 8];
    x.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(x)
}

fn check_sum(id: &[u8; ID_LEN], head: &[u8]) -> [u8; 8] {
    let mut h = Sha256::new();
    h.update(id);
    h.update(&head[..REC_HEADER - 8]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&h.finalize()[..8]);
    out
}

/// Ties a record to its file and its place in it.
fn bound_to(id: &[u8; ID_LEN], head: &[u8; REC_HEADER]) -> [u8; ID_LEN + REC_HEADER] {
    let mut aad = [0u8; ID_LEN + REC_HEADER];
    aad[..ID_LEN].copy_from_slice(id);
    aad[ID_LEN..].copy_from_slice(head);
    aad
}

/// Writes `blocks` as one group and returns the bytes written.
fn write_group(
    out: &mut dyn Write,
    aes: &Aes256Gcm,
    id: &[u8; ID_LEN],
    group: u64,
    number: &mut u64,
    store: &Store,
    blocks: &[u32],
) -> PosResult<u64> {
    let mut written = 0u64;
    let mut left = blocks;
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let (now, rest) = left.split_at(left.len().min(BLOCKS_PER_REC));
        left = rest;
        buf.clear();
        buf.reserve_exact(PAY_HEADER + now.len() * (4 + BLOCK));
        buf.extend_from_slice(&(store.len() as u64).to_le_bytes());
        buf.extend_from_slice(&(now.len() as u32).to_le_bytes());
        for no in now {
            buf.extend_from_slice(&no.to_le_bytes());
        }
        for no in now {
            let block = store.block(*no).ok_or_else(|| PosError::Validation("Database block missing while saving".into()))?;
            buf.extend_from_slice(block);
        }
        let nonce: [u8; NONCE_LEN] = random()?;
        let mut head = [0u8; REC_HEADER];
        head[..4].copy_from_slice(REC_MARK);
        head[4] = left.is_empty() as u8;
        head[8..16].copy_from_slice(&group.to_le_bytes());
        head[16..24].copy_from_slice(&number.to_le_bytes());
        head[24..28].copy_from_slice(&(buf.len() as u32).to_le_bytes());
        head[28..40].copy_from_slice(&nonce);
        let sum = check_sum(id, &head);
        head[40..].copy_from_slice(&sum);
        let tag = aes
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), &bound_to(id, &head), &mut buf)
            .map_err(|e| PosError::Validation(format!("Encryption failed: {}", e)))?;
        out.write_all(&head)?;
        out.write_all(&buf)?;
        out.write_all(&tag)?;
        written += (REC_HEADER + buf.len() + TAG_LEN) as u64;
        *number += 1;
        if left.is_empty() {
            return Ok(written);
        }
    }
}

/// Writes the whole database to a new file and puts it in place of `path`.
pub fn write_whole(key: &[u8; KEY_LEN], path: &Path, store: &Store) -> PosResult<Tail> {
    write_whole_after(key, path, store, &[])
}

fn write_whole_after(key: &[u8; KEY_LEN], path: &Path, store: &Store, before: &[u8]) -> PosResult<Tail> {
    let aes = cipher(key)?;
    let id: [u8; ID_LEN] = random()?;
    let all: Vec<u32> = (0..store.block_count()).collect();
    let mut number = 0;
    let mut end = FILE_HEADER as u64;
    crypto::atomic_write_with(path, |f| {
        let mut head = [0u8; FILE_HEADER];
        head[..8].copy_from_slice(MAGIC);
        head[8..8 + ID_LEN].copy_from_slice(&id);
        f.write_all(before)?;
        f.write_all(&head)?;
        end += write_group(f, &aes, &id, 0, &mut number, store, &all)?;
        Ok(())
    })?;
    Ok(Tail::new(id, end, end, 1, number))
}

/// Makes the second copy afresh from the live file. The live file is safe without it, so a failure
/// only means trying again later.
pub fn renew_copy(path: &Path, tail: &mut Tail) {
    let made = crypto::atomic_write_with(&crypto::previous_copy_path(path), |out| {
        let copied = std::io::copy(&mut File::open(path)?.take(tail.end), out)?;
        if copied != tail.end {
            return Err(damaged("the file is cut off"));
        }
        Ok(())
    });
    tail.copy_ok = made.is_ok();
}

/// Adds to the second copy what was just added to the live file after `from`.
fn add_to_copy(live: &mut File, path: &Path, from: u64, to: u64) -> std::io::Result<()> {
    let mut copy = OpenOptions::new().write(true).open(crypto::previous_copy_path(path))?;
    if copy.metadata()?.len() != from {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    live.seek(SeekFrom::Start(from))?;
    copy.seek(SeekFrom::Start(from))?;
    std::io::copy(&mut live.take(to - from), &mut copy).map(|_| ())
}

/// True if `path` is still the file that `tail` describes.
fn is_same_file(f: &mut File, tail: &Tail) -> std::io::Result<bool> {
    let mut head = [0u8; FILE_HEADER];
    if f.metadata()?.len() < tail.end {
        return Ok(false);
    }
    f.seek(SeekFrom::Start(0))?;
    f.read_exact(&mut head)?;
    Ok(&head[..8] == MAGIC && head[8..8 + ID_LEN] == tail.id)
}

/// Adds the changed blocks to the end of the file. Returns false, having changed nothing, if the file
/// is not the one that was written before; it must then be written whole.
pub fn add_changes(key: &[u8; KEY_LEN], path: &Path, store: &Store, tail: &mut Tail) -> PosResult<bool> {
    let mut f = match crypto::retry_if_busy(|| OpenOptions::new().read(true).write(true).open(path)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if !is_same_file(&mut f, tail)? {
        return Ok(false);
    }
    let blocks = store.dirty_blocks();
    let aes = cipher(key)?;
    let mut number = tail.next_number;
    let added = (|| -> PosResult<u64> {
        // Clears what an earlier save that did not finish may have left.
        if f.metadata()?.len() > tail.end {
            f.set_len(tail.end)?;
        }
        f.seek(SeekFrom::Start(tail.end))?;
        let n = write_group(&mut f, &aes, &tail.id, tail.next_group, &mut number, store, &blocks)?;
        // A save only counts once it is on the disk, so a failed flush is a failed save.
        f.sync_all()?;
        Ok(n)
    })();
    match added {
        Ok(n) => {
            // The live file is safely on the disk, so the copy need not be waited for.
            tail.copy_ok = tail.copy_ok && add_to_copy(&mut f, path, tail.end, tail.end + n).is_ok();
            tail.end += n;
            tail.next_group += 1;
            tail.next_number = number;
            Ok(true)
        }
        Err(e) => {
            // The save is reported as failed, so it must not come back at the next start.
            let _ = f.set_len(tail.end).and_then(|_| f.sync_all());
            Err(e)
        }
    }
}

/// `usize` bytes, or fewer if the file ends.
fn read_up_to(r: &mut dyn Read, buf: &mut Vec<u8>, n: usize) -> std::io::Result<()> {
    buf.clear();
    buf.reserve_exact(n);
    r.take(n as u64).read_to_end(buf).map(|_| ())
}

/// Disks write in sectors. After a power cut, a sector that was never written reads as zeros, which
/// encrypted data practically never contains. `bytes` are a record, or its part after the header.
fn has_unwritten_sector(bytes: &[u8], file_at: u64) -> bool {
    const SECTOR: usize = 512;
    let first = (SECTOR - (file_at % SECTOR as u64) as usize) % SECTOR;
    let zeros = |s: &[u8]| !s.is_empty() && s.iter().all(|b| *b == 0);
    zeros(&bytes[..first.min(bytes.len())]) || bytes.get(first..).map_or(false, |b| b.chunks(SECTOR).any(zeros))
}

/// Is there a record of a later save than `group` in the rest of the file?
fn has_later_group(r: &mut dyn Read, start: &[u8], id: &[u8; ID_LEN], group: u64) -> std::io::Result<bool> {
    let mut buf = start.to_vec();
    loop {
        for at in 0..buf.len().saturating_sub(REC_HEADER - 1) {
            let head = &buf[at..at + REC_HEADER];
            if &head[..4] == REC_MARK && head[40..] == check_sum(id, head) && le64(head, 8) > group {
                return Ok(true);
            }
        }
        let keep = buf.len().min(REC_HEADER - 1);
        let mut next = buf[buf.len() - keep..].to_vec();
        let mut more = Vec::new();
        read_up_to(r, &mut more, 1 << 20)?;
        if more.is_empty() {
            return Ok(false);
        }
        next.extend_from_slice(&more);
        buf = next;
    }
}

/// Reads records up to `limit` bytes into the file, handing each finished group to `apply`.
/// `apply` gets `(database length, block numbers, blocks)`.
fn read_records(
    key: &[u8; KEY_LEN],
    f: impl Read,
    limit: u64,
    on_damage: Damage,
    mut apply: impl FnMut(usize, &[u8], &[u8]) -> PosResult<()>,
) -> PosResult<Tail> {
    let aes = cipher(key)?;
    let mut r = BufReader::with_capacity(1 << 16, f.take(limit));
    let mut head = [0u8; FILE_HEADER];
    r.read_exact(&mut head).map_err(|_| damaged("the file is cut off"))?;
    if &head[..8] != MAGIC {
        return Err(damaged("unknown file format"));
    }
    let mut id = [0u8; ID_LEN];
    id.copy_from_slice(&head[8..8 + ID_LEN]);

    let mut at = FILE_HEADER as u64;
    let (mut group, mut number) = (0u64, 0u64);
    let (mut whole, mut end, mut end_number) = (0u64, 0u64, 0u64);
    // Records of a later group wait here until the group is complete. Such groups are small, except
    // after a restore or a compaction, which write the file whole instead.
    let mut waiting: Vec<Vec<u8>> = Vec::new();
    let mut raw = Vec::new();
    let mut body = Vec::new();
    loop {
        read_up_to(&mut r, &mut raw, REC_HEADER)?;
        if raw.is_empty() && waiting.is_empty() && group > 0 {
            break;
        }
        let mut good = false;
        let mut cut_off = raw.len() < REC_HEADER;
        body.clear();
        if !cut_off {
            let mut h = [0u8; REC_HEADER];
            h.copy_from_slice(&raw);
            let len = le32(&h, 24) as usize;
            if &h[..4] == REC_MARK
                && h[40..] == check_sum(&id, &h)
                && le64(&h, 8) == group
                && le64(&h, 16) == number
                && (PAY_HEADER..=MAX_PAYLOAD).contains(&len)
            {
                read_up_to(&mut r, &mut body, len + TAG_LEN)?;
                if body.len() < len + TAG_LEN {
                    cut_off = true;
                } else {
                    let unwritten = has_unwritten_sector(&body, at + REC_HEADER as u64);
                    let (data, tag) = body.split_at_mut(len);
                    let nonce = Nonce::from_slice(&h[28..40]);
                    good = aes
                        .decrypt_in_place_detached(nonce, &bound_to(&id, &h), data, Tag::from_slice(tag))
                        .is_ok();
                    cut_off = !good && unwritten;
                    let n = le32(data, 8) as usize;
                    good = good && len == PAY_HEADER + n * (4 + BLOCK);
                }
                if good {
                    at += (REC_HEADER + len + TAG_LEN) as u64;
                    number += 1;
                    body.truncate(len);
                    if group == 0 {
                        // The first group is the whole database: nothing before it to fall back to.
                        let n = le32(&body, 8) as usize;
                        let (nos, blocks) = body[PAY_HEADER..].split_at(n * 4);
                        apply(le64(&body, 0) as usize, nos, blocks)?;
                    } else {
                        waiting.push(std::mem::take(&mut body));
                    }
                    if h[4] == 1 {
                        for w in waiting.drain(..) {
                            let n = le32(&w, 8) as usize;
                            let (nos, blocks) = w[PAY_HEADER..].split_at(n * 4);
                            apply(le64(&w, 0) as usize, nos, blocks)?;
                        }
                        group += 1;
                        end = at;
                        end_number = number;
                        if group == 1 {
                            whole = at;
                        }
                    }
                }
            } else {
                cut_off = has_unwritten_sector(&raw, at);
            }
        }
        if good {
            continue;
        }
        if group == 0 {
            return Err(damaged("wrong key, wrong Windows user account, or the file was damaged"));
        }
        if on_damage == Damage::KeepReadable {
            break;
        }
        // An unfinished last save is normal after a power cut. Anything else is damage.
        let start = if raw.len() < REC_HEADER { &raw[..] } else { &body[..] };
        if !cut_off || has_later_group(&mut r, start, &id, group)? {
            return Err(damaged("part of the file cannot be read"));
        }
        break;
    }
    Ok(Tail::new(id, whole, end, group, end_number))
}

fn read_magic(r: &mut impl Read) -> PosResult<[u8; 8]> {
    let mut m = [0u8; 8];
    r.read_exact(&mut m).map_err(|_| damaged("the file is cut off"))?;
    Ok(m)
}

/// Is this a backup with a password?
pub fn has_backup_header(path: &Path) -> PosResult<bool> {
    Ok(&read_magic(&mut File::open(path)?)? == crypto::BK_MAGIC)
}

/// Reads either format into `store`, or only checks it. `size` is about how much `src` holds.
fn read_any(
    key: &[u8; KEY_LEN],
    mut src: impl Read,
    size: u64,
    limit: u64,
    on_damage: Damage,
    mut store: Option<&mut Store>,
) -> PosResult<Option<Tail>> {
    let no_ram = || PosError::Validation("Not enough memory to open the database".into());
    let magic = read_magic(&mut src)?;
    if &magic == crypto::ENC_MAGIC {
        let mut sealed = Vec::new();
        // One spare byte, or reading to the end would double the buffer just to see that nothing follows.
        sealed.try_reserve_exact(size as usize + 1).map_err(|_| no_ram())?;
        sealed.extend_from_slice(&magic);
        src.read_to_end(&mut sealed)?;
        let plain = crypto::decrypt_owned(key, sealed).map_err(|e| damaged(&e.to_string()))?;
        return match store {
            Some(s) => s.write(0, plain.bytes()).then_some(None).ok_or_else(no_ram),
            None => Ok(None),
        };
    }
    let tail = read_records(key, magic.chain(src), limit, on_damage, |len, nos, blocks| {
        let Some(store) = store.as_deref_mut() else {
            return Ok(());
        };
        if len != store.len() && !store.resize(len) {
            return Err(no_ram());
        }
        for (no, block) in nos.chunks_exact(4).zip(blocks.chunks_exact(BLOCK)) {
            let at = le32(no, 0) as usize * BLOCK;
            let n = len.saturating_sub(at).min(BLOCK);
            if n == 0 || !store.write(at, &block[..n]) {
                return Err(damaged("a block is out of place"));
            }
        }
        Ok(())
    })?;
    if let Some(store) = store {
        store.mark_saved();
    }
    Ok(Some(tail))
}

/// Reads a data file of either format. `limit` ignores what comes after that point.
pub fn load(key: &[u8; KEY_LEN], path: &Path, limit: Option<u64>, on_damage: Damage) -> PosResult<Loaded> {
    let mut store = Store::default();
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut tail = read_any(key, file, size, limit.unwrap_or(u64::MAX), on_damage, Some(&mut store))?;
    if let Some(tail) = tail.as_mut() {
        tail.copy_ok = File::open(crypto::previous_copy_path(path)).map_or(false, |mut copy| {
            copy.metadata().map_or(false, |m| m.len() == tail.end) && is_same_file(&mut copy, tail).unwrap_or(false)
        });
    }
    Ok(Loaded { store, tail })
}

/// Reads a backup of any kind into `store`, or only checks it. Also returns the header under which this
/// computer can go on using the backup's password, if it has one.
fn read_backup(
    key: &[u8; KEY_LEN],
    mut src: impl Read,
    size: u64,
    password: Option<&str>,
    store: Option<&mut Store>,
) -> PosResult<Option<Vec<u8>>> {
    let magic = read_magic(&mut src)?;
    if &magic != crypto::BK_MAGIC {
        return match read_any(key, magic.chain(src), size, u64::MAX, Damage::Refuse, store) {
            Ok(_) => Ok(None),
            Err(PosError::DataFileDamaged(_)) => Err(PosError::Validation(
                "This backup does not open here. It was made on another computer (or another Windows user) without a backup password, or the file is damaged".into(),
            )),
            Err(e) => Err(e),
        };
    }
    let unreadable = || PosError::Validation("This backup file is damaged".into());
    let mut header = [0u8; crypto::BACKUP_HEADER_LEN];
    header[..8].copy_from_slice(&magic);
    src.read_exact(&mut header[8..]).map_err(|_| unreadable())?;
    let (backup_key, header) = crypto::open_backup_header(key, &header, password)?;
    match read_any(&backup_key, src, size, u64::MAX, Damage::Refuse, store) {
        Ok(_) => Ok(Some(header)),
        Err(PosError::DataFileDamaged(_)) => Err(unreadable()),
        Err(e) => Err(e),
    }
}

/// Opens a backup of `size` bytes with this computer's key, or else with its backup password.
pub fn open_backup(
    key: &[u8; KEY_LEN],
    src: impl Read,
    size: u64,
    password: Option<&str>,
) -> PosResult<(Store, Option<Vec<u8>>)> {
    let mut store = Store::default();
    let header = read_backup(key, src, size, password, Some(&mut store))?;
    // Whatever takes this database over has to write its file whole.
    store.synced = false;
    Ok((store, header))
}

/// `open_backup` for a file that needs no password here.
pub fn open_own_backup(key: &[u8; KEY_LEN], path: &Path) -> PosResult<Store> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    open_backup(key, file, size, None).map(|(store, _)| store)
}

/// Can this backup be read in full on this computer?
pub fn is_readable(key: &[u8; KEY_LEN], path: &Path) -> bool {
    File::open(path).map_or(false, |f| {
        let size = f.metadata().map_or(0, |m| m.len());
        read_backup(key, f, size, None, None).is_ok()
    })
}

/// Writes a backup and reads it back to be sure. With `header` it also opens with a password.
pub fn write_backup(key: &[u8; KEY_LEN], header: Option<&[u8]>, path: &Path, store: &Store) -> PosResult<()> {
    let backup_key = match header {
        Some(h) => crypto::backup_key(key, h)?,
        None => *key,
    };
    let (key, header) = (&backup_key, header.unwrap_or(&[]));
    let same = if store.len() <= OLD_STYLE_BACKUP_MAX {
        let sealed = crypto::encrypt_from(key, store.len(), |out| {
            for no in 0..store.block_count() {
                let n = (store.len() - no as usize * BLOCK).min(BLOCK);
                out.extend_from_slice(store.block(no).map_or(&[][..], |b| &b[..n]));
            }
        })?;
        crypto::atomic_write_with(path, |f| {
            f.write_all(header)?;
            Ok(f.write_all(&sealed)?)
        })?;
        crypto::file_equals(path, header.len() as u64, &sealed)?
    } else {
        write_whole_after(key, path, store, header)?;
        let mut written = File::open(path)?;
        written.seek(SeekFrom::Start(header.len() as u64))?;
        let mut seen = 0u32;
        let mut same = true;
        read_records(key, written, u64::MAX, Damage::Refuse, |len, nos, blocks| {
            same = same && len == store.len();
            for (no, block) in nos.chunks_exact(4).zip(blocks.chunks_exact(BLOCK)) {
                same = same && store.block(le32(no, 0)) == Some(block);
                seen += 1;
            }
            Ok(())
        })?;
        same && seen == store.block_count()
    };
    if !same {
        let _ = std::fs::remove_file(path);
        return Err(PosError::Validation("The backup did not read back correctly. Check the backup drive".into()));
    }
    Ok(())
}
