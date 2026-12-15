//! VODKA port of Darner Ultrawide 1.0.5 loading artwork (GPL-3.0).
//! Crazy Potato / Elza Walker + Ai; scene composition tested with Piper.
//! Based on VI-Ultrawide by outcome.
#[path = "loading_signatures.rs"]
mod signatures;
use signatures::*;
pub type Patch = (usize, Vec<u8>, Vec<u8>);
pub const SUPPORTED_IMAGE: (u32,u32) = (0x6AF783D4, 0xB06D000);
pub const SETVP: usize = 0x13CBCA0;
const SETVP_CALLER: usize = 0x13CBB37;
const GENERIC_INIT_RET: usize = 0x40421B0;
pub const HUD_UPDATE: usize = 0x590C90;
pub const ART_COLOR_SITE: usize = 0x51822a9;
const ART_COLOR_ORIGINAL: &str = "498b07488d0dadfdffff";
fn rel(target: usize, next: usize) -> [u8; 4] {
    (target as i64 - next as i64).to_le_bytes()[..4].try_into().unwrap()
}
fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}
struct Asm { at: usize, c: Vec<u8>, labels: Vec<(&'static str, usize)>, fix: Vec<(usize, &'static str)> }
impl Asm {
    fn b(&mut self, h: &str) -> &mut Self { self.c.extend(hex(h)); self }
    fn d(&mut self, v: u32) -> &mut Self { self.c.extend(v.to_le_bytes()); self }
    fn to(&mut self, rva: usize) -> &mut Self { let n = self.at + self.c.len() + 4; self.c.extend(rel(rva, n)); self }
    fn j(&mut self, op: &str, l: &'static str) -> &mut Self { self.b(op); self.fix.push((self.c.len(), l)); self.c.extend([0; 4]); self }
    fn l(&mut self, l: &'static str) -> &mut Self { self.labels.push((l, self.c.len())); self }
    /// disp32 to `rva` for an instruction that has one imm8 after the displacement
    fn to_imm(&mut self, rva: usize) -> &mut Self { let n = self.at + self.c.len() + 5; self.c.extend(rel(rva, n)); self }
    #[cfg(test)]
    fn rva(&self, l: &str) -> usize { self.at + self.labels.iter().find(|x| x.0 == l).unwrap().1 }
    fn resolve(&mut self) {
        for (p, l) in std::mem::take(&mut self.fix) {
            let t = self.labels.iter().find(|x| x.0 == l).unwrap_or_else(|| panic!("label {l}")).1;
            self.c[p..p + 4].copy_from_slice(&rel(t, p + 4));
        }
    }
}
pub type StartupView = (u32,u32,u32,u32,u32,u32); // buffer w,h; viewport w,x,h,y
pub fn startup_view_dimensions(w:u32,h:u32)->Option<StartupView> {
    let fit=u32::try_from(u64::from(h)*16/9).ok()?;
    (fit>0 && w>fit).then(||(w,h,fit,(w-fit)/2,h,0))
}
fn loading_transition_viewport(a:&mut Asm,at:usize,(w,h,fit,x,vh,y):StartupView) {
    a.b("9c504152"); // 24 bytes; caller at rsp+0x18
    a.b("833d").to_imm(at+40).b("01").j("0f84","transition_vp_eligible");
    a.b("833d").to_imm(at+40).b("02").j("0f85","transition_vp_done");
    // AA_2 used a different wrapper for the second loading movie. Defer
    // the wrapper check until the constructor and resource are validated.
    a.b("483b0d").to(at+48).j("0f84","transition_vp_done"); // must be a new movie
    a.b("833d").to_imm(at+64).b("00").j("0f85","transition_vp_done");
    a.l("transition_vp_eligible");
    a.b("488d05").to(SETVP_CALLER).b("4839442418").j("0f85","transition_vp_done");
    a.b("488d05").to(GENERIC_INIT_RET).b("48398424c8000000").j("0f85","transition_vp_done");
    a.b("4885f6").j("0f84","transition_vp_done");
    a.b("4885d2").j("0f84","transition_vp_done");
    a.b("488d05").to(0x6568900).b("483906").j("0f85","transition_vp_done");
    a.b("48837e7000").j("0f85","transition_vp_done");
    a.b("488b86b00000004885c0").j("0f84","transition_vp_done");
    for hash in [0u32,0xab274720,0x944fa9d9,0x3d88f3f5] {
        a.b("8138").d(hash).j("0f84","transition_vp_done");
    }
    a.b("48b8").d(w).d(h).b("483902").j("0f85","transition_vp_done");
    a.b("48394210").j("0f85","transition_vp_done");
    a.b("48837a0800").j("0f85","transition_vp_done");
    // First claim changes phase; the second claim is independent, so the
    // gameplay gate remains closed for all unrelated movies.
    a.b("833d").to_imm(at+40).b("01").j("0f85","transition_vp_second");
    a.b("b80100000041ba03000000f0440fb115").to(at+40).j("0f85","transition_vp_done");
    a.b("488b86b0000000448b10448915").to(at+120); // first resource hash
    a.b("488935").to(at+56).b("48890d").to(at+48).j("e9","transition_vp_apply");
    a.l("transition_vp_second");
    a.b("833d").to_imm(at+40).b("02").j("0f85","transition_vp_done");
    a.b("483b35").to(at+56).j("0f84","transition_vp_second_ok");
    // Narrow exception: only the exact resource pair seen in AA_2.
    // The original caller/type/ID/geometry guards still apply.
    a.b("448b15").to(at+120).b("4181fa").d(0x05a2166e).j("0f85","transition_vp_done");
    a.b("488b86b00000008138").d(0x163d37a4).j("0f85","transition_vp_done");
    a.l("transition_vp_second_ok");
    a.b("483b0d").to(at+48).j("0f84","transition_vp_done");
    a.b("31c041ba01000000f0440fb115").to(at+64).j("0f85","transition_vp_done");
    a.b("488935").to(at+128).b("48890d").to(at+72);
    a.l("transition_vp_apply");
    // Capture actual resource hash synchronously; invalidate the worker's
    // publication on each claim. Header +208 active hash, +216 checked hash.
    a.b("31c08905").to(at+216);
    a.b("488b86b0000000448b10448915").to(at+208);
    a.b("c74208").d(x).b("c74210").d(fit);
    if y!=0 {a.b("c7420c").d(y);}
    if vh!=h {a.b("c74214").d(vh);}
    a.l("transition_vp_done").b("415a589d");
}
fn loading_transition_refresh(a:&mut Asm,at:usize,(w,h,fit,x,vh,y):StartupView) {
    a.b("9c504152");
    a.b("4c8d15").to(0x2a81197).b("4c39542418").j("0f85","transition_gameplay");
    a.b("31c041ba01000000f0440fb115").to(at+40).j("e9","transition_refresh_done");
    a.l("transition_gameplay");
    a.b("4c8d15").to(0x2a810f9).b("4c39542418").j("0f85","transition_refresh_done");
    a.b("b8020000008705").to(at+40); // irrevocably close startup gate
    a.b("4885c9").j("0f84","transition_refresh_done");
    a.b("483b0d").to(at+56).j("0f85","transition_refresh_done");
    a.b("488b81c00000004885c0").j("0f84","transition_refresh_done");
    a.b("483b05").to(at+48).j("0f85","transition_refresh_done");
    a.b("49ba").d(w).d(h).b("4c3990a8000000").j("0f85","transition_refresh_done");
    a.b("49ba").d(x).d(y).b("4c3990b0000000").j("0f85","transition_refresh_done");
    a.b("49ba").d(fit).d(vh).b("4c3990b8000000").j("0f85","transition_refresh_done");
    a.b("8089cc00000040");
    a.l("transition_refresh_done").b("415a589d");
}

// Chain an already validated entry detour instead of replacing its behavior.
// A stock entry replays its complete prologue and returns to the first
// untouched instruction. Only known E9/NOP patches may be chained.
fn loading_movie_entry(list: &mut Vec<Patch>, a: &mut Asm, at: usize, site: usize, original: Vec<u8>, viewport: bool, dims:StartupView) -> Option<()> {
    let stub=a.at+a.c.len();
    if viewport {loading_transition_viewport(a,at,dims);} else {loading_transition_refresh(a,at,dims);}
    let mut jump=vec![0xe9];
    jump.extend(rel(stub,site+5));
    jump.resize(original.len(),0x90);
    if let Some(p)=list.iter_mut().find(|p|p.0==site) {
        if p.1!=original || p.2.len()!=original.len() || p.2[0]!=0xe9 || p.2[5..].iter().any(|b|*b!=0x90) {return None}
        let disp=i32::from_le_bytes(p.2[1..5].try_into().ok()?);
        let target=(site+5).wrapping_add_signed(disp as isize);
        a.b("e9").to(target);
        p.2=jump;
    } else {
        a.c.extend(&original);
        a.b("e9").to(site+original.len());
        list.push((site,original,jump));
    }
    Some(())
}
fn loading_anchor_offsets(w:u32,h:u32,s:f32)->Option<(f32,f32,f32)> {
    if w==0 || h==0 || !s.is_finite() || s<=0.0 || s>=1.0 {return None}
    let (w,h)=(w as f32,h as f32);
    let crop=(w*9.0/16.0-h)*0.5;
    if crop<=0.0 || (w*s*9.0/16.0-h).abs()>2.0 {return None}
    Some((w*(1.0-s),h*(1.0-s)*0.5,-crop))
}
// AL: preserve the matched signature pointer through identity revalidation.
// Modify only the freshly composed 2D matrix, not Cxform or animation data.
fn loading_foreground_dispatch_hook(a:&mut Asm,at:usize,list:&mut Vec<Patch>,factor:f32,buffer:(u32,u32),stretch_background:bool)->Option<()> {
    if list.iter().any(|p|p.0==ART_COLOR_SITE){return None}
    let stub=a.at+a.c.len();
    a.b("9c5041524153"); // flags, rax, r10, r11; 32 bytes
    a.b("4d8b56204d85d2").j("0f84","fg_color_done");
    a.b("4c3b15").to(at+80).j("0f85","fg_color_done"); // selected root
    a.b("4d395720").j("0f85","fg_color_done"); // child root
    a.b("4d397730").j("0f85","fg_color_done"); // child immediate parent
    a.b("488d05").to(0x663fb60).b("49394500").j("0f85","fg_color_done"); // shape data type
    a.b("8b05").to(at+216).b("85c0").j("0f84","fg_color_done");
    a.b("3b05").to(at+208).j("0f85","fg_color_done"); // checked == active movie hash
    a.j("4c8d15","fg_color_table").j("4c8d1d","fg_color_end");
    a.l("fg_color_loop");
    a.b("8b05").to(at+216).b("413b02").j("0f85","fg_color_next");
    a.b("498b4570493b4204").j("0f85","fg_color_next");
    a.b("498b4578493b420c").j("0f84","fg_color_hit");
    a.l("fg_color_next").b("4983c2144d39da").j("0f82","fg_color_loop");
    a.j("e9","fg_color_done");
    a.l("fg_color_hit");
    // R10 must remain the matched table row; use RAX for the root recheck.
    a.b("8b05").to(at+216).b("413b02").j("0f85","fg_color_done");
    a.b("3b05").to(at+208).j("0f85","fg_color_done");
    a.b("498b4620483b05").to(at+80).j("0f85","fg_color_done");
    if !factor.is_finite() || factor<=0.0 || factor>=1.0 {return None}
    a.b("41f6450b02").j("0f85","fg_color_done"); // 2D only
    // AK logs: root=[0.15,0,0,0;0,0.15,0,-1080] at 7680x2160.
    // Apply the affine in that buffer coordinate space. Scaling the
    // already-cropped screen matrix requires conjugating the root origin.
    let (w,h)=buffer;
    let (gap_x,fit_y,_)=loading_anchor_offsets(w,h,factor)?;
    if stretch_background {a.j("4c8d1d","fg_bg_table").b("4d39da").j("0f83","fg_background");}
    // Save low lanes with legacy SSE (upper lanes unchanged). Original
    // RSP+110 matrix is now +150; include the translation lanes +15c/+16c.
    a.b("4883ec200f1104240f114c2410");
    a.b("b8").d(factor.to_bits()).b("660f6ec8");
    for off in [0x150u32,0x154,0x15c,0x160,0x164,0x16c] {
        a.b("f30f108424").d(off).b("f30f59c1f30f118424").d(off);
    }
    // Fit height exactly fills the visible rectangle; center and bottom
    // anchors therefore have the same vertical stage origin.
    a.b("b8").d(fit_y.to_bits()).b("660f6ec8f30f108424").d(0x16c).b("f30f58c1f30f118424").d(0x16c);
    a.b("418b02");
    for hash in FG_LEFT_BOTTOM {a.b("3d").d(hash).j("0f84","fg_fit_restore");}
    for hash in FG_RIGHT_BOTTOM {a.b("3d").d(hash).j("0f84","fg_right_anchor");}
    a.b("b8").d((gap_x*0.5).to_bits()).j("e9","fg_add_x");
    a.l("fg_right_anchor").b("b8").d(gap_x.to_bits());
    a.l("fg_add_x").b("660f6ec8f30f108424").d(0x15c).b("f30f58c1f30f118424").d(0x15c);
    a.l("fg_fit_restore");
    a.b("0f1004240f104c24104883c420");
    a.b("83cb40").j("e9","fg_color_done");
    if stretch_background {
        // Apply identical screen-space Y affine to all matched background
        // shapes. Preserve X row, individual parallax and Cxform.
        a.l("fg_background").b("4883ec200f1104240f114c2410");
        a.b("b8").d(factor.to_bits()).b("660f6ec8");
        for off in [0x160u32,0x164,0x16c] {
            a.b("f30f108424").d(off).b("f30f59c1f30f118424").d(off);
        }
        a.b("b8").d(fit_y.to_bits()).b("660f6ec8f30f108424").d(0x16c).b("f30f58c1f30f118424").d(0x16c);
        a.b("0f1004240f104c24104883c420");
        a.b("83cb40");
    }
    a.l("fg_color_done").b("415b415a589d");
    a.b("498b07488d0d").to(0x5182060);
    let original=hex(ART_COLOR_ORIGINAL);
    a.b("e9").to(ART_COLOR_SITE+original.len());
    a.l("fg_color_table");
    for &(hash,bounds) in FOREGROUND_SIGNATURES.iter().chain(COMPANION_SIGNATURES.iter()) {
        a.d(hash);
        for v in bounds {a.d((v as f32).to_bits());}
    }
    if stretch_background {
        a.l("fg_bg_table");
        for (hash,bounds) in BACKGROUND_SIGNATURES {
            a.d(hash);
            for v in bounds {a.d((v as f32).to_bits());}
        }
    }
    a.l("fg_color_end");
    let mut jump=vec![0xe9];jump.extend(rel(stub,ART_COLOR_SITE+5));jump.resize(original.len(),0x90);
    list.push((ART_COLOR_SITE,original,jump));Some(())
}
pub const LOADING_MEM:usize=0x4000;
pub fn loading_release_patches(list:&mut Vec<Patch>,at:usize,(w,h,_,_,_,_):StartupView,stretch:bool)->Option<()> {
    let factor=(16.0*f64::from(h)/(9.0*f64::from(w))) as f32;
    loading_anchor_offsets(w,h,factor)?;
    let dims=(w,h,w,0,h,0);
    if at.checked_add(LOADING_MEM)? > i32::MAX as usize {return None}
    let mut candidate=list.clone();
    let mut a=Asm{at:at+0x100,c:vec![],labels:vec![],fix:vec![]};
    loading_movie_entry(&mut candidate,&mut a,at,SETVP,hex("56574883ec68"),true,dims)?;
    loading_movie_entry(&mut candidate,&mut a,at,HUD_UPDATE,hex("5657534883ec30"),false,dims)?;
    loading_foreground_dispatch_hook(&mut a,at,&mut candidate,factor,(w,h),stretch)?;
    a.resolve();
    if a.c.len()+0x100>LOADING_MEM{return None}
    candidate.insert(0,(a.at,vec![0;a.c.len()],a.c));
    *list=candidate;
    Some(())
}
/// Safety: the aligned allocation and mapped title must remain live for this worker.
pub unsafe fn loading_identity_worker(addr:usize, base:usize, image_size:usize) {
    use std::sync::atomic::{AtomicU64,Ordering};
    use std::time::{Duration,Instant};
    let load=|off:usize| unsafe { (&*((addr+off) as *const AtomicU64)).load(Ordering::Acquire) };
    let store=|off:usize,v:u64| unsafe { (&*((addr+off) as *const AtomicU64)).store(v,Ordering::Release) };
    let read64=|p:u64,off:usize| -> Option<u64> { let p=usize::try_from(p).ok()?.checked_add(off)?; Some(u64::from_le_bytes(super::patches::peek(p,8)?.try_into().ok()?)) };
    let read32=|p:u64,off:usize| -> Option<u32> { let p=usize::try_from(p).ok()?.checked_add(off)?; Some(u32::from_le_bytes(super::patches::peek(p,4)?.try_into().ok()?)) };
    let rva=|p:u64| usize::try_from(p).ok()?.checked_sub(base).filter(|&v|v<image_size);
    let start=Instant::now();
    let mut second_seen=false;
    let mut last_live=Instant::now();
    while start.elapsed()<Duration::from_secs(1800) {
        let second=load(72);
        let (wrapper,movie)=if second!=0 {(load(128),second)} else {(load(56),load(48))};
        let active=load(208) as u32;
        let candidate=(||{
            if wrapper==0 || movie==0 || active==0 || read64(wrapper,0xc0)!=Some(movie) || read64(wrapper,0).and_then(rva)!=Some(0x6568900){return None}
            let branch=read64(movie,0x90)?;
            let root=read64(branch,0x28)?;
            if read64(root,0).and_then(rva)!=Some(0x6633e00) || read64(root,0x20)!=Some(root){return None}
            let hash=read64(wrapper,0xb0).and_then(|p|read32(p,0))?;
            if hash!=active || read64(wrapper,0xc0)!=Some(movie) || load(208) as u32!=active || load(72)!=second || (if second==0 {load(48)}else{load(72)})!=movie {return None}
            Some((root,u64::from(hash)))
        })().unwrap_or((0,0));
        if load(80)!=candidate.0 || load(216)!=candidate.1 {
            store(216,0);
            store(80,candidate.0);
            if load(208)==candidate.1 && load(72)==second {store(216,candidate.1);}
        }
        if second!=0 && candidate.0!=0 {second_seen=true;last_live=Instant::now();}
        if second_seen && candidate.0==0 && last_live.elapsed()>Duration::from_secs(5) {break}
        std::thread::sleep(Duration::from_millis(if candidate.0==0 {50}else{20}));
    }
    store(216,0);store(80,0);
}

use std::ffi::c_void;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualFree(addr: *mut c_void, size: usize, ty: u32) -> i32;
    fn FlushInstructionCache(process: *mut c_void, base: *const c_void, len: usize) -> i32;
}
/// Only free a candidate that was never installed.
pub(crate) fn free_uninstalled(ptr: usize) {
    unsafe { VirtualFree(ptr as *mut c_void, 0, 0x8000); }
}
/// Caller holds the existing host gate. Failure must stop startup.
pub(crate) fn write_verified(base: usize, plan: &[Patch]) -> Result<(), String> {
    let read = |rva: usize, n: usize| super::patches::peek(base.checked_add(rva)?, n);
    for (rva, old, new) in plan {
        if old.len() != new.len() || old.is_empty() || read(*rva, old.len()).as_ref() != Some(old) {
            return Err(format!("preflight mismatch at {rva:#x}"));
        }
    }
    for (rva, _, new) in plan {
        let addr = base.checked_add(*rva).ok_or("address overflow")?;
        let mut protection = 0u32;
        if unsafe { crate::sys::VirtualProtect(addr as *mut c_void, new.len(), 0x40, &mut protection) } == 0 {
            return Err(format!("VirtualProtect failed at {rva:#x}"));
        }
        unsafe { std::ptr::copy_nonoverlapping(new.as_ptr(), addr as *mut u8, new.len()); }
        let flushed = unsafe { FlushInstructionCache(-1isize as *mut c_void, addr as *const c_void, new.len()) } != 0;
        let mut previous = 0u32;
        let restored = unsafe { crate::sys::VirtualProtect(addr as *mut c_void, new.len(), protection, &mut previous) } != 0;
        if !flushed || !restored || read(*rva, new.len()).as_deref() != Some(new.as_slice()) {
            return Err(format!("write verification failed at {rva:#x}"));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn geometry() {
        assert_eq!(startup_view_dimensions(7680,2160),Some((7680,2160,3840,1920,2160,0)));
        assert_eq!(loading_anchor_offsets(7680,2160,0.5),Some((3840.0,540.0,-1080.0)));
        assert_eq!(startup_view_dimensions(3840,2160),None);
        assert_eq!(loading_anchor_offsets(3840,2160,1.0),None);
    }
    #[test] fn signature_sets() {
        let fg=FOREGROUND_SIGNATURES.iter().chain(COMPANION_SIGNATURES.iter()).copied().collect::<std::collections::HashSet<_>>();
        let bg=BACKGROUND_SIGNATURES.iter().copied().collect::<std::collections::HashSet<_>>();
        assert_eq!(fg.len(),63); assert_eq!(bg.len(),146); assert!(fg.is_disjoint(&bg));
        assert!(fg.contains(&(0x05a2166e,[-4900,-2440,30680,20540])));
    }
    #[test] fn production_detours() {
        let at=0xB300000;
        for stretch in [false,true] {
            let mut list=vec![];
            assert!(loading_release_patches(&mut list,at,(7680,2160,3840,1920,2160,0),stretch).is_some());
            assert_eq!(list.len(),4); assert_eq!(list[0].0,at+0x100);
            assert!(list[0].2.len()+0x100<=LOADING_MEM);
            for site in [SETVP,HUD_UPDATE,ART_COLOR_SITE] {assert_eq!(list.iter().filter(|p|p.0==site).count(),1);}
            assert!(!list[0].2.windows(4).any(|b|b==hex("f048ff05")));
            assert!(!list[0].2.windows(5).any(|b|b==hex("f0480fc105")));
        }
    }
    #[test] fn background_y_only() {
        let at=0xB300000;let mut a=Asm{at:at+0x100,c:vec![],labels:vec![],fix:vec![]};let mut list=vec![];
        loading_foreground_dispatch_hook(&mut a,at,&mut list,0.5,(7680,2160),true).unwrap();a.resolve();
        assert_eq!(a.rva("fg_bg_table")-a.rva("fg_color_table"),63*20);
        assert_eq!(a.rva("fg_color_end")-a.rva("fg_bg_table"),146*20);
        let code=&a.c[a.rva("fg_background")-a.at..a.rva("fg_color_done")-a.at];
        for off in [0x160u32,0x164,0x16c] {let mut s=hex("f30f118424");s.extend(off.to_le_bytes());assert!(code.windows(s.len()).any(|b|b==s.as_slice()));}
        for off in [0x150u32,0x154,0x158,0x15c,0x168] {let mut s=hex("f30f118424");s.extend(off.to_le_bytes());assert!(!code.windows(s.len()).any(|b|b==s.as_slice()));}
    }
}
