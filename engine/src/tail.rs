use crate::{Decoder, Event};
use std::{
    fs::File,
    io::{self, Read, Seek},
    path::PathBuf,
};

pub struct Tail {
    path: PathBuf,
    file: Option<File>,
    decoder: Decoder,
}
impl Tail {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            file: None,
            decoder: Decoder::default(),
        }
    }
    // On I/O failure the caller hides the window. The next poll starts a fresh session.
    pub fn poll(&mut self) -> io::Result<Vec<Event>> {
        let result = self.read();
        if result.is_err() {
            self.file = None
        }
        result
    }
    #[cfg(unix)]
    fn fresh(&mut self) -> io::Result<Option<File>> {
        use std::os::unix::fs::MetadataExt;
        let meta = self.path.metadata()?;
        let restart = match &mut self.file {
            None => true,
            Some(file) => {
                meta.ino() != file.metadata()?.ino() || meta.len() < file.stream_position()?
            }
        };
        if restart {
            Ok(Some(File::open(&self.path)?))
        } else {
            Ok(None)
        }
    }
    // Identity and length come from one handle opened by path, and on restart that handle is
    // kept, so a swap between the check and the open cannot slip through.
    #[cfg(windows)]
    fn fresh(&mut self) -> io::Result<Option<File>> {
        let fresh = File::open(&self.path)?;
        let fresh_id = id(&fresh)?;
        let restart = match &mut self.file {
            None => true,
            Some(file) => {
                fresh_id != id(file)? || fresh.metadata()?.len() < file.stream_position()?
            }
        };
        if restart { Ok(Some(fresh)) } else { Ok(None) }
    }
    fn read(&mut self) -> io::Result<Vec<Event>> {
        let fresh = self.fresh()?;
        let restart = fresh.is_some();
        if let Some(file) = fresh {
            self.file = Some(file);
            self.decoder = Decoder::default();
        }
        let mut out = vec![];
        if restart {
            out.push(Event::Reset)
        }
        let mut buf = [0; 65536];
        let file = self.file.as_mut().unwrap();
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            for event in self.decoder.push(&buf[..n]) {
                if restart {
                    match event {
                        // A mulligan request already in the file may be answered by now, and the
                        // screen may have changed since: no fan until a fresh request.
                        Event::Hover(_) | Event::Mulligan(_) => continue,
                        // Login and account lines stay: later matches do not repeat the login.
                        Event::Full(..) | Event::End | Event::Reset => out.retain(|event| {
                            matches!(event, Event::Reset | Event::Login(_) | Event::Account(..))
                        }),
                        _ => (),
                    }
                }
                out.push(event)
            }
        }
        Ok(out)
    }
}

// Volume serial and file index name the open file itself, so a replacement of the same length
// differs. If Windows gives no identity, every poll fails and the window stays hidden rather than
// risking cards from a replaced log.
#[cfg(windows)]
fn id(file: &File) -> io::Result<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64;
    Ok((info.dwVolumeSerialNumber, index))
}
