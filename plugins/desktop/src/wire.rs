#![allow(non_snake_case)]
use std::io::{
    ErrorKind::{TimedOut, WouldBlock},
    Read, Write,
};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;
pub struct C {
    s: UnixStream,
    n: u32,
    pub g: Vec<(u32, String, u32)>,
}
fn u(b: &[u8]) -> u32 {
    u32::from_le_bytes(b.try_into().unwrap())
}
fn er(e: std::io::Error) -> String {
    if matches!(e.kind(), WouldBlock | TimedOut) { "timed out".into() } else { e.to_string() }
}
pub fn S(s: &str) -> Vec<u8> {
    let mut b = W(&[s.len() as u32 + 1]);
    b.extend(s.as_bytes());
    b.resize((b.len() + 4) & !3, 0);
    b
}
pub fn W(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|w| w.to_le_bytes()).collect()
}
pub fn fixed(v: f64) -> u32 {
    ((v * 256.0).round() as i32) as u32
}
pub struct A<'a>(pub &'a [u8], pub usize);
impl<'a> A<'a> {
    pub fn u(&mut self) -> u32 {
        let v = self.0.get(self.1..self.1 + 4).map_or(0, u);
        self.1 += 4;
        v
    }
    pub fn s(&mut self) -> String {
        let n = self.u() as usize;
        let v = self.0.get(self.1..self.1 + n).unwrap_or(&[]);
        self.1 += n.div_ceil(4) * 4;
        String::from_utf8_lossy(v.strip_suffix(&[0]).unwrap_or(v)).into_owned()
    }
}
impl C {
    pub fn open(p: &Path) -> Result<C, String> {
        let s = UnixStream::connect(p).map_err(er)?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut c = C { s, n: 1, g: vec![] };
        c.w(1, 1, &W(&[2]))?;
        let mut g = vec![];
        c.y(|o, op, b| {
            if o == 2 && op == 0 {
                let mut a = A(b, 0);
                g.push((a.u(), a.s(), a.u()));
            }
        })?;
        c.g = g;
        Ok(c)
    }
    pub fn id(&mut self) -> u32 {
        self.n += 1;
        self.n
    }
    pub fn has(&self, i: &str) -> bool {
        self.g.iter().any(|x| x.1 == i)
    }
    pub fn wait_forever(&self) {
        self.s.set_read_timeout(None).ok();
    }
    pub fn b(&mut self, i: &str, m: u32) -> Result<(u32, u32), String> {
        let x = self.g.iter().find(|x| x.1 == i).ok_or(format!("no {i}"))?;
        let (n, v) = (x.0, x.2.min(m));
        Ok((self.bn(n, i, v)?, v))
    }
    pub fn bn(&mut self, n: u32, i: &str, v: u32) -> Result<u32, String> {
        let id = self.id();
        let mut a = W(&[n]);
        a.extend(S(i));
        a.extend(W(&[v, id]));
        self.w(2, 0, &a)?;
        Ok(id)
    }
    pub fn c(&mut self, o: u32, op: u16, s: &str) -> Result<u32, String> {
        let id = self.id();
        let mut a = W(&[id]);
        a.extend(S(s));
        self.w(o, op, &a)?;
        Ok(id)
    }
    pub fn w(&mut self, o: u32, op: u16, a: &[u8]) -> Result<(), String> {
        let mut m = W(&[o, ((8 + a.len() as u32) << 16) | op as u32]);
        m.extend(a);
        self.s.write_all(&m).map_err(er)
    }
    pub fn send_fd(&mut self, o: u32, op: u16, a: &[u8], fd: std::os::fd::BorrowedFd<'_>) -> Result<(), String> {
        let mut m = W(&[o, ((8 + a.len() as u32) << 16) | op as u32]);
        m.extend(a);
        seimei_core::sys::send_fds(&self.s, &m, &[fd]).map_err(er)
    }
    pub fn ev(&mut self) -> Result<(u32, u16, Vec<u8>), String> {
        let mut h = [0u8; 8];
        self.s.read_exact(&mut h).map_err(er)?;
        self.ev_body(h)
    }
    pub fn ev_within(&mut self, d: Duration) -> Result<Option<(u32, u16, Vec<u8>)>, String> {
        self.s.set_read_timeout(Some(d)).ok();
        let mut h = [0u8; 8];
        let mut got = 0;
        while got < 8 {
            match self.s.read(&mut h[got..]) {
                Ok(0) => {
                    self.s.set_read_timeout(None).ok();
                    return Err("closed".into());
                }
                Ok(n) => got += n,
                Err(e) if got == 0 && matches!(e.kind(), WouldBlock | TimedOut) => {
                    self.s.set_read_timeout(None).ok();
                    return Ok(None);
                }
                Err(e) => {
                    self.s.set_read_timeout(None).ok();
                    return Err(er(e));
                }
            }
        }
        self.s.set_read_timeout(None).ok();
        self.ev_body(h).map(Some)
    }
    fn ev_body(&mut self, h: [u8; 8]) -> Result<(u32, u16, Vec<u8>), String> {
        let (o, w) = (u(&h[..4]), u(&h[4..8]));
        let (n, op) = ((w >> 16) as usize, (w & 0xffff) as u16);
        if n < 8 {
            return Err("bad message".into());
        }
        let mut b = vec![0u8; n - 8];
        self.s.read_exact(&mut b).map_err(er)?;
        if o == 1 && op == 0 {
            return Err(A(&b, 8).s());
        }
        Ok((o, op, b))
    }
    pub fn y(&mut self, mut f: impl FnMut(u32, u16, &[u8])) -> Result<(), String> {
        let cb = self.id();
        self.w(1, 0, &W(&[cb]))?;
        loop {
            let (o, op, b) = self.ev()?;
            if o == cb && op == 0 {
                return Ok(());
            }
            f(o, op, &b);
        }
    }
}
