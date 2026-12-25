use crate::wire::Record;
use std::{
    ffi::c_void,
    io, ptr, slice,
    time::{Duration, Instant},
};

type Handle = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn CreateFileMappingW(
        file: Handle,
        security: *const c_void,
        protect: u32,
        hi: u32,
        lo: u32,
        name: *const u16,
    ) -> Handle;
    fn MapViewOfFile(h: Handle, access: u32, hi: u32, lo: u32, len: usize) -> *mut u8;
    fn UnmapViewOfFile(p: *const u8) -> i32;
    fn CreateMutexW(security: *const c_void, owned: i32, name: *const u16) -> Handle;
    fn ReleaseMutex(h: Handle) -> i32;
    fn CreateEventW(
        security: *const c_void,
        manual: i32,
        signalled: i32,
        name: *const u16,
    ) -> Handle;
    fn SetEvent(h: Handle) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
    fn WaitForMultipleObjects(n: u32, h: *const Handle, all: i32, ms: u32) -> u32;
    fn CloseHandle(h: Handle) -> i32;
}

const PAGE_READWRITE: u32 = 4;
const FILE_MAP_ALL_ACCESS: u32 = 0xf001f;
const ERROR_ALREADY_EXISTS: i32 = 183;
const SYNCHRONIZE: u32 = 0x0010_0000;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_ABANDONED: u32 = 0x80;
const WAIT_TIMEOUT: u32 = 258;
const MAX_WAIT_OBJECTS: usize = 64;

const HEADER: usize = 16;
pub const MASTER_CAPACITY: u32 = 0x2000;
pub const CLIENT_CAPACITY: u32 = 0x190_0000;
const STALL: Duration = Duration::from_secs(5);

struct Owned(Handle);

unsafe impl Send for Owned {}

impl Owned {
    fn new(h: Handle) -> io::Result<Owned> {
        if h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Owned(h))
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(name: &str, suffix: &str) -> Vec<u16> {
    format!("{name}{suffix}-IPCWrapper")
        .encode_utf16()
        .chain([0])
        .collect()
}

fn ms(t: Duration) -> u32 {
    t.as_millis().min(60_000) as u32
}

pub struct Event(Owned);

impl Event {
    pub fn create(name: &str) -> io::Result<Event> {
        let name = wide(name, "");
        Ok(Event(Owned::new(unsafe {
            CreateEventW(ptr::null(), 0, 0, name.as_ptr())
        })?))
    }
}

#[derive(Clone, Copy)]
enum Word {
    Get,
    Put,
    Capacity,
    Pending,
}

pub struct Stream {
    base: *mut u8,
    capacity: usize,
    pub created: bool,
    mutex: Owned,
    written: Owned,
    avail: Owned,
    _mapping: Owned,
}

unsafe impl Send for Stream {}

struct Guard<'a>(&'a Stream);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.mutex.0) };
    }
}

impl Stream {
    pub fn open(name: &str, capacity: u32) -> io::Result<Stream> {
        unsafe {
            let mutex = Owned::new(CreateMutexW(ptr::null(), 0, wide(name, "_mutex").as_ptr()))?;
            let written = Owned::new(CreateEventW(
                ptr::null(),
                0,
                0,
                wide(name, "_written").as_ptr(),
            ))?;
            let avail = Owned::new(CreateEventW(
                ptr::null(),
                0,
                0,
                wide(name, "_avail").as_ptr(),
            ))?;
            if !matches!(
                WaitForSingleObject(mutex.0, ms(STALL)),
                WAIT_OBJECT_0 | WAIT_ABANDONED
            ) {
                return Err(io::Error::other(format!("{name}: mutex is stuck")));
            }
            let len = capacity as usize + HEADER;
            let mem = wide(name, "_mem");
            let mapping = CreateFileMappingW(
                usize::MAX as Handle,
                ptr::null(),
                PAGE_READWRITE,
                0,
                len as u32,
                mem.as_ptr(),
            );
            let created = io::Error::last_os_error().raw_os_error() != Some(ERROR_ALREADY_EXISTS);
            let result = Owned::new(mapping).and_then(|m| {
                let base = MapViewOfFile(m.0, FILE_MAP_ALL_ACCESS, 0, 0, len);
                if base.is_null() {
                    Err(io::Error::last_os_error())
                } else {
                    Ok((m, base))
                }
            });
            let (mapping, base) = match result {
                Ok(v) => v,
                Err(e) => {
                    ReleaseMutex(mutex.0);
                    return Err(e);
                }
            };
            let s = Stream {
                base,
                capacity: capacity as usize,
                created,
                mutex,
                written,
                avail,
                _mapping: mapping,
            };
            if created {
                s.set(Word::Capacity, capacity as usize);
            }
            let found = s.get(Word::Capacity);
            ReleaseMutex(s.mutex.0);
            if found != capacity as usize {
                return Err(io::Error::other(format!(
                    "{name}: capacity is {found}, expected {capacity}"
                )));
            }
            Ok(s)
        }
    }

    fn get(&self, w: Word) -> usize {
        unsafe { self.base.cast::<u32>().add(w as usize).read_volatile() as usize }
    }
    fn set(&self, w: Word, v: usize) {
        unsafe {
            self.base
                .cast::<u32>()
                .add(w as usize)
                .write_volatile(v as u32)
        }
    }

    fn lock(&self) -> io::Result<Guard<'_>> {
        match unsafe { WaitForSingleObject(self.mutex.0, ms(STALL)) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => {}
            _ => return Err(io::Error::other("stream mutex is stuck")),
        }
        let guard = Guard(self);
        if self.get(Word::Get) > self.capacity
            || self.get(Word::Put) > self.capacity
            || self.get(Word::Pending) > self.capacity
        {
            return Err(io::Error::other("stream header is corrupt"));
        }
        Ok(guard)
    }

    pub fn pending(&self) -> usize {
        self.get(Word::Pending)
    }

    fn read_some(&self, out: &mut [u8]) -> io::Result<usize> {
        let _guard = self.lock()?;
        let n = out.len().min(self.get(Word::Pending));
        let get = self.get(Word::Get) % self.capacity;
        let first = n.min(self.capacity - get);
        for (offset, part) in [(get, 0..first), (0, first..n)] {
            unsafe {
                let ring = slice::from_raw_parts_mut(self.base.add(HEADER + offset), part.len());
                out[part].copy_from_slice(ring);
                ring.fill(0);
            }
        }
        self.set(Word::Get, (get + n) % self.capacity);
        self.set(Word::Pending, self.get(Word::Pending) - n);
        unsafe { SetEvent(self.avail.0) };
        Ok(n)
    }

    fn write_some(&self, data: &[u8]) -> io::Result<usize> {
        let _guard = self.lock()?;
        let n = data.len().min(self.capacity - self.get(Word::Pending));
        let put = self.get(Word::Put) % self.capacity;
        let first = n.min(self.capacity - put);
        for (offset, part) in [(put, 0..first), (0, first..n)] {
            unsafe { slice::from_raw_parts_mut(self.base.add(HEADER + offset), part.len()) }
                .copy_from_slice(&data[part]);
        }
        self.set(Word::Put, (put + n) % self.capacity);
        self.set(Word::Pending, self.get(Word::Pending) + n);
        unsafe { SetEvent(self.written.0) };
        Ok(n)
    }

    fn transfer(
        &self,
        len: usize,
        event: &Owned,
        mut step: impl FnMut(usize) -> io::Result<usize>,
    ) -> io::Result<()> {
        let (mut done, mut last) = (0, Instant::now());
        while done < len {
            let n = step(done)?;
            if n > 0 {
                (done, last) = (done + n, Instant::now());
            } else if last.elapsed() > STALL {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the other side of the stream stopped",
                ));
            } else {
                unsafe { WaitForSingleObject(event.0, 100) };
            }
        }
        Ok(())
    }

    pub fn read_exact(&self, out: &mut [u8]) -> io::Result<()> {
        self.transfer(out.len(), &self.written, |done| {
            self.read_some(&mut out[done..])
        })
    }

    pub fn write_all(&self, data: &[u8]) -> io::Result<()> {
        self.transfer(data.len(), &self.avail, |done| {
            self.write_some(&data[done..])
        })
    }

    pub fn read_u32(&self) -> io::Result<u32> {
        let mut b = [0; 4];
        self.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    pub fn write_record(&self, r: &Record) -> io::Result<()> {
        let mut b = Vec::with_capacity(12 + r.body.len());
        for v in [r.body.len() as u32, r.id, r.browser] {
            b.extend(v.to_le_bytes());
        }
        b.extend(&r.body);
        self.write_all(&b)
    }

    pub fn read_record(&self) -> io::Result<Option<Record>> {
        if self.pending() == 0 {
            return Ok(None);
        }
        let (len, id, browser) = (self.read_u32()?, self.read_u32()?, self.read_u32()?);
        if len > 128 << 20 {
            return Err(io::Error::other(format!(
                "record of {len} bytes is too large"
            )));
        }
        let mut body = vec![0; len as usize];
        self.read_exact(&mut body)?;
        Ok(Some(Record { id, browser, body }))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe { UnmapViewOfFile(self.base) };
    }
}

pub fn wait_for_data<'a>(
    streams: impl Iterator<Item = &'a Stream>,
    extra: &Event,
    timeout: Duration,
) {
    let handles: Vec<Handle> = [extra.0 .0]
        .into_iter()
        .chain(streams.map(|s| s.written.0))
        .take(MAX_WAIT_OBJECTS)
        .collect();
    unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms(timeout)) };
}

pub struct Process(Owned);

impl Process {
    pub fn open(pid: u32) -> io::Result<Process> {
        Ok(Process(Owned::new(unsafe {
            OpenProcess(SYNCHRONIZE, 0, pid)
        })?))
    }
    pub fn running(&self) -> bool {
        unsafe { WaitForSingleObject(self.0 .0, 0) == WAIT_TIMEOUT }
    }
}

pub fn name_from(b: &[u8]) -> Option<&str> {
    std::str::from_utf8(b.split(|c| *c == 0).next()?)
        .ok()
        .filter(|s| !s.is_empty() && s.len() < b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_survive_wrapping_and_splitting() {
        let name = format!("MinimalWebhelperTest_{}", std::process::id());
        let writer = Stream::open(&name, 1000).unwrap();
        let reader = Stream::open(&name, 1000).unwrap();
        assert!(writer.created && !reader.created);
        let make = |i: u32| Record {
            id: i,
            browser: 7,
            body: (0..i * 37 % 3001).map(|b| (b + i) as u8).collect(),
        };
        let t = std::thread::spawn(move || {
            (0..500).for_each(|i| writer.write_record(&make(i)).unwrap())
        });
        for i in 0..500 {
            let r = loop {
                if let Some(r) = reader.read_record().unwrap() {
                    break r;
                }
                std::thread::yield_now();
            };
            assert_eq!(r, make(i));
        }
        t.join().unwrap();
        assert_eq!(reader.pending(), 0);
    }
}
