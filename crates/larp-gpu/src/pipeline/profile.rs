//! Optional startup measurements. Keep paths and shader bytes out of the reports.
//! Driver times are for whole PSOs, including every stage in the combination.
use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::{Shader, Translated};

struct Report {
    pipelines: BufWriter<File>,
    shaders: BufWriter<File>,
    native: HashMap<String, (usize, u16, bool)>,
}

impl Report {
    fn open(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let file = |kind| File::create_new(dir.join(format!("{}-{kind}.csv", std::process::id())));
        let mut pipelines = BufWriter::with_capacity(128 * 1024, file("pipelines")?);
        let mut shaders = BufWriter::with_capacity(128 * 1024, file("shaders")?);
        writeln!(
            pipelines,
            "pso,kind,action,driver_us,first,pixel,quad,fallback,targets,bias,clamp_bits,slope_bits"
        )?;
        writeln!(
            shaders,
            "source,stage,variant,translation_us,dxbc,bytes,native_bytes,vgprs,wave64,resources,replaced"
        )?;
        Ok(Self {
            pipelines,
            shaders,
            native: HashMap::new(),
        })
    }
}

fn report() -> Option<&'static Mutex<Option<Report>>> {
    static REPORT: OnceLock<Option<Mutex<Option<Report>>>> = OnceLock::new();
    REPORT
        .get_or_init(|| {
            let path = std::env::var_os("LARP_PIPELINE_PROFILE").filter(|s| !s.is_empty())?;
            match Report::open(Path::new(&path)) {
                Ok(out) => Some(Mutex::new(Some(out))),
                Err(e) => {
                    tracing::warn!(error = %e, "cannot open pipeline profile");
                    None
                }
            }
        })
        .as_ref()
}

fn write(f: impl FnOnce(&mut Report) -> io::Result<()>) {
    let Some(out) = report() else { return };
    let mut lock = out.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = lock.as_mut()
        && let Err(e) = f(r)
    {
        *lock = None;
        drop(lock);
        tracing::warn!(error = %e, "stopped writing pipeline profile");
    }
}

pub(super) fn flush() {
    write(|r| {
        r.pipelines.flush()?;
        r.shaders.flush()
    });
}

pub(super) fn native(hash: &str, programs: &[larp_shader::NativeProgram]) {
    use larp_shader::HwStage;
    if report().is_none() {
        return;
    }
    if let Some(p) = programs.iter().find(|p| {
        matches!(
            p.stage,
            HwStage::Vs | HwStage::Ps | HwStage::Ms | HwStage::Cs
        )
    }) {
        write(|r| {
            r.native
                .insert(hash.to_owned(), (p.code.len(), p.vgprs, p.wave64));
            Ok(())
        });
    }
}

pub(super) fn shader(s: &Shader, variant: &str, t: &Translated, ns: u64) {
    if report().is_none() {
        return;
    }
    let (dxbc, len) = {
        let bytes = t.dxil.lock().unwrap_or_else(|e| e.into_inner());
        let Some(bytes) = bytes.as_deref() else {
            return;
        };
        let Some(header) = bytes.get(4..20) else {
            return;
        };
        (u128::from_be_bytes(header.try_into().unwrap()), bytes.len())
    };
    write(|r| {
        let (native, regs, wave) = r.native.get(&s.hash).copied().unwrap_or_default();
        writeln!(
            r.shaders,
            "{},{},{variant},{},{dxbc:032x},{len},{native},{regs},{},{},{}",
            s.hash,
            s.stage,
            ns / 1000,
            u8::from(wave),
            t.used.len(),
            u8::from(t.replaced)
        )
    });
}

#[derive(Clone, Copy)]
struct Context {
    first: u64,
    pixel: Option<u64>,
    quad: bool,
    fallback: bool,
    state: (u32, i32, u32, u32),
}

thread_local! {
    static CURRENT: Cell<Option<Context>> = const { Cell::new(None) };
}

pub(super) struct Scope(Option<Context>);

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

pub(super) fn enter(
    first: &Shader,
    pixel: Option<&Shader>,
    quad: bool,
    fallback: bool,
    state: (u32, i32, u32, u32),
) -> Option<Scope> {
    report()?;
    let id = |s: &Shader| u64::from_str_radix(&s.hash, 16).ok();
    let context = Context {
        first: id(first)?,
        pixel: pixel.and_then(id),
        quad,
        fallback,
        state,
    };
    Some(Scope(CURRENT.replace(Some(context))))
}

pub(super) fn pipeline(name: &str, kind: &str, action: &str, elapsed: Duration) {
    let Some(c) = CURRENT.get() else { return };
    let (targets, bias, clamp, slope) = c.state;
    write(|r| {
        let pixel = c.pixel.map(|p| format!("{p:016x}")).unwrap_or_default();
        writeln!(
            r.pipelines,
            "{name},{kind},{action},{},{:016x},{pixel},{},{},{targets},{bias},{clamp},{slope}",
            elapsed.as_micros(),
            c.first,
            u8::from(c.quad),
            u8::from(c.fallback)
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoring_profile_scope_preserves_outer_job() {
        let outer = Context {
            first: 42,
            pixel: None,
            quad: false,
            fallback: false,
            state: (0, 0, 0, 0),
        };
        let previous = CURRENT.replace(Some(outer));
        let inner = Scope(CURRENT.replace(Some(Context { first: 7, ..outer })));
        assert_eq!(CURRENT.get().unwrap().first, 7);
        drop(inner);
        assert_eq!(CURRENT.replace(previous).unwrap().first, 42);
    }

    #[test]
    fn report_preserves_existing_files() {
        let dir = std::env::temp_dir().join(format!("vodka-profile-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        drop(Report::open(&dir).unwrap());
        assert_eq!(
            Report::open(&dir).err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        for kind in ["shaders", "pipelines"] {
            let path = dir.join(format!("{}-{kind}.csv", std::process::id()));
            assert!(std::fs::read_to_string(&path).unwrap().contains(','));
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }
}
