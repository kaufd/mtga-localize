use crate::{Decoder, Event};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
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
    fn read(&mut self) -> io::Result<Vec<Event>> {
        let meta = self.path.metadata()?;
        let restart = match &mut self.file {
            None => true,
            Some(file) => {
                #[cfg(unix)]
                let replaced = meta.ino() != file.metadata()?.ino();
                #[cfg(not(unix))]
                let replaced = meta.created()? != file.metadata()?.created()?;
                replaced || meta.len() < file.stream_position()?
            }
        };
        if restart {
            self.file = Some(File::open(&self.path)?);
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
                        Event::Hover(_) => continue,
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
