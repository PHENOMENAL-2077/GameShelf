//! One flat file holding every icon, so startup is a single sequential read.
use std::{fs, io::{ErrorKind, Read, Write}, path::{Path, PathBuf}, sync::Arc};

pub const ICON: usize = 128;
pub const BYTES: usize = ICON * ICON * 4;
const MAGIC: &[u8; 8] = b"GSHELF01";

#[derive(Clone)]
pub struct Entry {
    pub file: String,
    pub modified: u64,
    pub size: u64,
    pub icon: Option<Arc<Vec<u8>>>,
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("GameShelf");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn path_for(folder: &Path) -> PathBuf {
    let mut h = 0xcbf29ce484222325u64;
    for b in folder.to_string_lossy().to_lowercase().bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    data_dir().join(format!("icons-{h:016x}.bin"))
}

/// Read the cache one icon at a time. False if missing or damaged (it is then rebuilt).
pub fn each(folder: &Path, mut f: impl FnMut(Entry)) -> bool {
    let Ok(file) = fs::File::open(path_for(folder)) else { return false };
    let mut r = std::io::BufReader::with_capacity(1 << 16, file);
    let mut go = || -> std::io::Result<()> {
        fn take(r: &mut impl Read, n: usize) -> std::io::Result<Vec<u8>> {
            let mut v = vec![0; n];
            r.read_exact(&mut v).map(|_| v)
        }
        fn num(r: &mut impl Read) -> std::io::Result<u64> {
            let mut b = [0; 8];
            r.read_exact(&mut b).map(|_| u64::from_le_bytes(b))
        }
        if take(&mut r, 8)? != MAGIC {
            return Err(ErrorKind::InvalidData.into());
        }
        for _ in 0..num(&mut r)? {
            let len = num(&mut r)? as usize;
            if len > 4096 {
                return Err(ErrorKind::InvalidData.into());
            }
            let file = String::from_utf8(take(&mut r, len)?).map_err(|_| ErrorKind::InvalidData)?;
            let (modified, size) = (num(&mut r)?, num(&mut r)?);
            let icon = if num(&mut r)? == 0 { None } else { Some(Arc::new(take(&mut r, BYTES)?)) };
            f(Entry { file, modified, size, icon });
        }
        Ok(())
    };
    go().is_ok()
}

/// Writes a new cache one icon at a time, then swaps it in.
pub struct Writer {
    f: std::io::BufWriter<fs::File>,
    tmp: PathBuf,
    path: PathBuf,
}

impl Writer {
    pub fn new(folder: &Path, count: usize) -> std::io::Result<Self> {
        let path = path_for(folder);
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let mut f = std::io::BufWriter::new(fs::File::create(&tmp)?);
        f.write_all(MAGIC)?;
        f.write_all(&(count as u64).to_le_bytes())?;
        Ok(Writer { f, tmp, path })
    }
    pub fn put(&mut self, e: &Entry) -> std::io::Result<()> {
        let f = &mut self.f;
        f.write_all(&(e.file.len() as u64).to_le_bytes())?;
        f.write_all(e.file.as_bytes())?;
        for n in [e.modified, e.size, e.icon.is_some() as u64] {
            f.write_all(&n.to_le_bytes())?;
        }
        e.icon.as_ref().map_or(Ok(()), |i| f.write_all(i))
    }
    pub fn finish(mut self) -> std::io::Result<()> {
        self.f.flush()?;
        drop(self.f);
        fs::rename(&self.tmp, &self.path)
    }
}

/// Current folder contents. Metadata comes with the listing, so no file is opened.
pub fn list(folder: &Path) -> std::io::Result<Vec<Entry>> {
    use std::os::windows::fs::MetadataExt;
    let mut out = Vec::new();
    for e in fs::read_dir(folder)? {
        let Ok(e) = e else { continue };
        let Ok(m) = e.metadata() else { continue };
        if m.file_attributes() & 0x6 != 0 {
            continue; // hidden or system
        }
        let Ok(file) = e.file_name().into_string() else { continue };
        out.push(Entry { file, modified: m.last_write_time(), size: m.file_size(), icon: None });
    }
    Ok(out)
}
