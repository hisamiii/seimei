use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;
const SE: u64 = 0x40045564;
const SK: u64 = 0x40045565;
const SR: u64 = 0x40045566;
const SA: u64 = 0x40045567;
const DS: u64 = 0x405C5503;
const AS: u64 = 0x401C5504;
const DC: u64 = 0x5501;
const DD: u64 = 0x5502;
const SYN: u16 = 0;
const KEY: u16 = 1;
const REL: u16 = 2;
const ABS: u16 = 3;
const X: u16 = 0;
const Y: u16 = 1;
const WH: u16 = 6;
const WL: u16 = 8;
const RG: f64 = 65535.0;
const SH: u16 = 42;
fn sl(s: f64) {
    std::thread::sleep(Duration::from_secs_f64(s));
}
pub fn button(n: &str) -> Option<u16> {
    match n {
        "left" => Some(0x110),
        "right" => Some(0x111),
        "middle" => Some(0x112),
        _ => None,
    }
}
const ROWS: &str = "1234567890-=\t!@#$%^&*()_+\t2\nqwertyuiop[]\tQWERTYUIOP{}\t16\nasdfghjkl;'`\tASDFGHJKL:\"~\t30\n\\zxcvbnm,./\t|ZXCVBNM<>?\t43";
const NAMED: &str = "esc,escape=1\nbackspace=14\ntab=15\nenter,return=28\nctrl,control=29\nshift=42\nalt=56\nspace=57\ncapslock=58\nsuper,meta,win=125\naltgr=100\nhome=102\nup=103\npageup,pgup=104\nleft=105\nright=106\nend=107\ndown=108\npagedown,pgdn=109\ninsert=110\ndelete,del=111\nmenu=139\nprint=99\nf1=59\nf2=60\nf3=61\nf4=62\nf5=63\nf6=64\nf7=65\nf8=66\nf9=67\nf10=68\nf11=87\nf12=88";
static CH: LazyLock<HashMap<char, (u16, bool)>> = LazyLock::new(|| {
    let mut m = HashMap::from([(' ', (57, false)), ('\n', (28, false)), ('\t', (15, false))]);
    for l in ROWS.lines() {
        let p: Vec<&str> = l.split('\t').collect();
        let f: u16 = p[2].parse().unwrap();
        for (i, (a, b)) in p[0].chars().zip(p[1].chars()).enumerate() {
            m.insert(a, (f + i as u16, false));
            m.insert(b, (f + i as u16, true));
        }
    }
    m
});
static KS: LazyLock<HashMap<String, u16>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    for l in NAMED.lines() {
        let (ns, c) = l.rsplit_once('=').unwrap();
        let c: u16 = c.parse().unwrap();
        for n in ns.split(',') {
            m.insert(n.into(), c);
        }
    }
    for (c, (k, sh)) in CH.iter() {
        if !sh && !c.is_whitespace() {
            m.insert(c.to_string(), *k);
        }
    }
    m
});
pub struct Device {
    f: Option<File>,
    ptr: bool,
    sink: Option<PathBuf>,
}
fn io(f: &File, r: u64, a: libc::c_ulong) -> std::io::Result<()> {
    // SAFETY: the uinput requests take an int or a pointer to a struct that outlives the call.
    if unsafe { libc::ioctl(f.as_raw_fd(), r as _, a) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
impl Device {
    pub fn new(ptr: bool, sink: Option<PathBuf>) -> Device {
        Device { f: None, ptr, sink }
    }
    fn open(&mut self) -> Result<(), String> {
        if let Some(s) = &self.sink {
            self.f = Some(std::fs::OpenOptions::new().create(true).append(true).open(s).map_err(|e| e.to_string())?);
            return Ok(());
        }
        use std::os::unix::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/uinput")
            .map_err(|e| format!("/dev/uinput: {e}"))?;
        let set = |r: u64, a: libc::c_ulong| io(&f, r, a).map_err(|e| format!("uinput: {e}"));
        let name: &[u8] = if self.ptr {
            for e in [KEY, REL, ABS] {
                set(SE, e as _)?;
            }
            for c in [0x110, 0x111, 0x112] {
                set(SK, c)?;
            }
            for c in [WL, WH] {
                set(SR, c as _)?;
            }
            for c in [X, Y] {
                set(SA, c as _)?;
                let mut a = [0u8; 28];
                a[0..2].copy_from_slice(&c.to_ne_bytes());
                a[12..16].copy_from_slice(&(RG as i32).to_ne_bytes());
                set(AS, a.as_ptr() as _)?;
            }
            b"seimei pointer"
        } else {
            set(SE, KEY as _)?;
            for c in 1..249 {
                set(SK, c)?;
            }
            b"seimei keyboard"
        };
        let mut d = [0u8; 92];
        for (i, v) in [0x06u16, 0x5E1, 0x5E1, 1].iter().enumerate() {
            d[i * 2..i * 2 + 2].copy_from_slice(&v.to_ne_bytes());
        }
        d[8..8 + name.len()].copy_from_slice(name);
        set(DS, d.as_ptr() as _)?;
        set(DC, 0)?;
        sl(0.6);
        self.f = Some(f);
        Ok(())
    }
    fn emit(&mut self, ev: &[(u16, u16, i32)]) -> Result<(), String> {
        if self.f.is_none() {
            self.open()?;
        }
        let mut d = vec![];
        for &(t, c, v) in ev.iter().chain([(SYN, 0, 0)].iter()) {
            d.extend([0u8; 16]);
            d.extend(t.to_ne_bytes());
            d.extend(c.to_ne_bytes());
            d.extend(v.to_ne_bytes());
        }
        self.f.as_mut().unwrap().write_all(&d).map_err(|e| format!("uinput: {e}"))
    }
    pub fn move_to(&mut self, fx: f64, fy: f64) -> Result<(), String> {
        let at = |f: f64| (f.clamp(0.0, 1.0) * RG).round_ties_even() as i32;
        self.emit(&[(ABS, X, at(fx)), (ABS, Y, at(fy))])
    }
    pub fn click(&mut self, b: u16, n: i64) -> Result<(), String> {
        for _ in 0..n {
            self.emit(&[(KEY, b, 1)])?;
            sl(0.03);
            self.emit(&[(KEY, b, 0)])?;
            sl(0.08);
        }
        Ok(())
    }
    pub fn scroll(&mut self, dy: i64) -> Result<(), String> {
        for _ in 0..dy.abs() {
            self.emit(&[(REL, WL, if dy > 0 { -1 } else { 1 })])?;
            sl(0.02);
        }
        Ok(())
    }
    pub fn combo(&mut self, spec: &str) -> Result<(), String> {
        let mut cs = vec![];
        for n in spec.to_lowercase().replace(' ', "").split('+') {
            cs.push(*KS.get(n).ok_or_else(|| format!("unknown key \"{n}\""))?);
        }
        for &c in &cs {
            self.emit(&[(KEY, c, 1)])?;
            sl(0.01);
        }
        for &c in cs.iter().rev() {
            self.emit(&[(KEY, c, 0)])?;
            sl(0.01);
        }
        Ok(())
    }
    pub fn type_text(&mut self, t: &str, d: f64) -> Result<(), String> {
        let mut bad: Vec<char> = t.chars().filter(|c| !CH.contains_key(c)).collect();
        if !bad.is_empty() {
            bad.sort();
            bad.dedup();
            return Err(format!("can only type ASCII text, not {}", bad.iter().take(10).collect::<String>()));
        }
        for ch in t.chars() {
            let (c, sh) = CH[&ch];
            if sh {
                self.emit(&[(KEY, SH, 1)])?;
            }
            self.emit(&[(KEY, c, 1)])?;
            self.emit(&[(KEY, c, 0)])?;
            if sh {
                self.emit(&[(KEY, SH, 0)])?;
            }
            sl(d);
        }
        Ok(())
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        if let (Some(f), None) = (&self.f, &self.sink) {
            let _ = io(f, DD, 0);
        }
    }
}
