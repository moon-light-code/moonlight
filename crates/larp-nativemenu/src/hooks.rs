//! What runs on the title's threads: the six detours and the row slots.
//!
//! Every title object is read through [`peek`] (a page that cannot be read
//! is a failed check, not a fault) and checked before it is written; a check
//! that fails turns the rows off for the run, with one line.
//!
//! Threads. What the exe shows (build 1.0.2.1, read statically): the menu's
//! work is the settings app's update (`0x142350ff0`, which calls the
//! presenter's update) and message handling (`0x14131cf20`: the tab build
//! and its sections finish, the restore prompts), and the binding system's
//! two-way write of a row's `Value` (`0x140592520`), which calls the row's
//! listener after the write. None of these takes a lock, and the binding
//! system expects pushes from other OS threads: its notify handles a push
//! at once only on its own OS thread (a per-thread handle compared with
//! its own) and queues it under its lock on any other. Live checks saw the
//! sections finish, the presenter's update and the listener each on more
//! than one OS thread in one session. Whether two of them can run at the
//! same time (a job-system rule that runs them one after the other) was not
//! found. So nothing here relies on their being serialised:
//!
//! - our row objects are written and read one field at a time, each at its
//!   own width as one atomic access (`rows::Obj`), never through a
//!   reference to the object, so a write of the title's beside ours leaves
//!   every field one value or the other;
//! - a row's state of ours is atomics (`listed` taken by exchange, so an
//!   object is appended once; the selection it shows and the one the player
//!   asked for, `apply::RowState`); its binding path is under a lock never
//!   held across a call into the title, and every push works on a copy of
//!   it (the push helpers append the member to the path they are given);
//! - the player's change is never left out: it is recorded on the row and
//!   the row is queued for the apply thread until that takes the latest;
//! - the menu's copies of the settings block are written field by field at
//!   their width (`larp_hle::settings::keep_copies_in_step`), where the
//!   title writes them on its own side without a lock too;
//! - the settings' lock is never held across a file write
//!   (`larp_hle::settings::set` writes after it), so the short reads of the
//!   settings here (`listed`, `option`) wait for no disk.
//!
//! Defensive, not established: that the title never frees or moves the
//! presenter while one of our entries runs (the presenter is read from its
//! global at each entry, and an entry that finds another leaves it alone).

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use larp_game::hooks::SettingsMenu;
use larp_game::settings::BLOCK_SIZE;
use larp_hle::settings::Listing;

use crate::apply::{self, RowState};
use crate::guard::GUARD;
use crate::image::peek;
use crate::plan::{self, Section, Widget};
use crate::rows::{self, Class, Obj};
use crate::text::{self, Texts, joaat};

/// The functions as they were.
pub(crate) static TEXT_RESOLVE: AtomicUsize = AtomicUsize::new(0);
pub(crate) static TAB_LIST_BUILD: AtomicUsize = AtomicUsize::new(0);
pub(crate) static SECTIONS_FINISH: AtomicUsize = AtomicUsize::new(0);
pub(crate) static PRESENTER_UPDATE: AtomicUsize = AtomicUsize::new(0);
pub(crate) static RESTORE_DEFAULT: AtomicUsize = AtomicUsize::new(0);
pub(crate) static RESTORE_ALL: AtomicUsize = AtomicUsize::new(0);
pub(crate) static RADIO_ACTION: AtomicUsize = AtomicUsize::new(0);

pub(crate) static MENU: OnceLock<Menu> = OnceLock::new();

/// The most tabs the list is given one more at, and the most sections and
/// rows of a section believed (a larger count is not the list read right).
const MOST_TABS: u32 = 32;
const MOST_SECTIONS: u32 = 256;
const MOST_ROWS: u32 = 1024;

/// One row: the plan's, its object (ours, never freed: the title may hold
/// it until it releases it), whether the title lists it, the binding path
/// slot 9 last gave it, and what it shows and was asked. A list's row has
/// an object per entry too (`entries`), and whether its entries are shown.
pub(crate) struct Row {
    pub plan: plan::Row,
    pub class: Class,
    index: usize,
    obj: usize,
    listed: AtomicBool,
    path: Mutex<Option<Vec<u64>>>,
    pub state: RowState,
    entries: Vec<Entry>,
    /// The list is open (its entry rows shown); a press on its first row
    /// asked to open or close it (taken at the open menu's next update).
    open: AtomicBool,
    toggle: AtomicBool,
    /// An entry was picked: the list's rows show it at the next update.
    dirty: AtomicBool,
    /// The option is of no use now ([`plan::NEEDS`]): the row is disabled.
    disabled: AtomicBool,
    /// A list's entries the menus leave out in this run (bit `n`, entry
    /// `n`): shown disabled.
    unavailable: AtomicU64,
}

/// One of a list's entry rows: its object, whether the title lists it and
/// the binding path slot 9 last gave it.
struct Entry {
    obj: usize,
    listed: AtomicBool,
    path: Mutex<Option<Vec<u64>>>,
}

/// Which object of a row: the row's own, or entry row `n` of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Own,
    Entry(usize),
}

/// A field's new bytes, by its width.
#[derive(Debug, Clone, Copy)]
enum Bits {
    U8(u8),
    U32(u32),
}

/// The row kinds whose table part the image holds (`image::check_*`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Kinds {
    pub disabled_rows: bool,
    pub dropdowns: bool,
}

/// The tab, its rows and texts, and the title's functions they use, for
/// the image at `base`.
pub(crate) struct Menu {
    pub t: &'static SettingsMenu,
    pub base: usize,
    pub rows: Vec<Row>,
    pub kinds: Kinds,
    /// The rows' objects in address order, with their row's index and part.
    by_obj: Vec<(usize, usize, Part)>,
    pub texts: Texts,
    pub tab: u32,
    pub heading: u32,
    /// The copies of the class vtables (switch, whole, float) and of the two
    /// sub-objects', with the slots of ours.
    vtables: [usize; 5],
    /// A check failed: the rows are off for the run.
    off: AtomicBool,
    /// The values' revision the rows last showed.
    seen: AtomicU64,
    /// The first time of each warning was said.
    said: [AtomicBool; 8],
    /// The options the last build of the tab left out, as its line said.
    left_out: Mutex<Vec<&'static str>>,
}

/// A change the native menu asks for goes to the settings off the title's
/// thread (the file is written in it); each one the apply thread finished
/// moves this, so the rows show the values again.
pub(crate) static LOCAL: AtomicU64 = AtomicU64::new(0);

/// The settings' revision with ours.
fn revision() -> u64 {
    larp_hle::settings::revision().wrapping_add(LOCAL.load(Ordering::Acquire))
}

fn plausible(p: usize) -> bool {
    (0x1_0000..0x7FFF_FFFF_0000).contains(&p) && p.is_multiple_of(8)
}

/// Writes `v` at `at` in a title object, at its width as one access.
///
/// # Safety
/// `at` lies in a title object just read through [`peek`] (so mapped),
/// which the title writes there itself on this thread (its heap, writable),
/// aligned for `v`.
unsafe fn poke32(at: usize, v: u32) {
    debug_assert!(at.is_multiple_of(4));
    // SAFETY: by the caller.
    unsafe { std::sync::atomic::AtomicU32::from_ptr(at as *mut u32) }.store(v, Ordering::Release);
}

/// As [`poke32`], for a pointer.
///
/// # Safety
/// As [`poke32`].
unsafe fn poke64(at: usize, v: u64) {
    debug_assert!(at.is_multiple_of(8));
    // SAFETY: by the caller.
    unsafe { AtomicU64::from_ptr(at as *mut u64) }.store(v, Ordering::Release);
}

impl Menu {
    /// The tab for the table `t` of the image at `base`, whose vtables are
    /// copied from the image (compared with the table before, `image::check`).
    pub fn new(t: &'static SettingsMenu, base: usize, kinds: Kinds) -> Result<Menu, String> {
        let l = &t.layout;
        let copy =
            |vt: larp_game::hooks::Vtable, ours: &[(usize, usize)]| -> Result<usize, String> {
                let mut slots: Vec<usize> = (0..vt.slots.len())
                    .map(|i| peek::<usize>(base + vt.rva + 8 * i))
                    .collect::<Option<_>>()
                    .ok_or_else(|| format!("the vtable at title+{:#x} cannot be read", vt.rva))?;
                for &(i, f) in ours {
                    slots[i] = f;
                }
                Ok(Box::leak(slots.into_boxed_slice()).as_ptr() as usize)
            };
        let class_slots = [
            (0, row_release as *const () as usize),
            (7, row_refresh as *const () as usize),
            (8, row_condition as *const () as usize),
            (9, row_notify as *const () as usize),
            (l.listener_slots / 8, listener_release as *const () as usize),
            (
                l.listener_slots / 8 + 1,
                listener_changed as *const () as usize,
            ),
        ];
        let c = t.row_classes;
        let vtables = [
            copy(c.switch, &class_slots)?,
            copy(c.whole, &class_slots)?,
            copy(c.float, &class_slots)?,
            copy(c.sub_08, &[(0, row_release_08 as *const () as usize)])?,
            copy(c.sub_10, &[(0, row_release_10 as *const () as usize)])?,
        ];
        Ok(Menu::with_vtables(t, base, kinds, vtables))
    }

    /// The tab for the table `t` of the image at `base`, with these copies
    /// of the row classes' vtables (`new`; stand-ins in a test).
    fn with_vtables(
        t: &'static SettingsMenu,
        base: usize,
        kinds: Kinds,
        vtables: [usize; 5],
    ) -> Menu {
        let l = &t.layout;
        let size = l
            .row_size_switch
            .max(l.row_size_number)
            .next_multiple_of(16);
        let plan = plan::plan_with(kinds.dropdowns);
        // 16-aligned, as the title's row pool hands rows out; never
        // referenced again but through `rows::Obj`.
        let alloc = || Box::leak(vec![0u128; size / 16].into_boxed_slice()).as_mut_ptr() as usize;
        let rows: Vec<Row> = plan
            .rows
            .into_iter()
            .enumerate()
            .map(|(index, p)| Row {
                class: Class::of(p.widget),
                plan: p,
                index,
                obj: alloc(),
                listed: AtomicBool::new(false),
                path: Mutex::new(None),
                state: RowState::new(),
                entries: if p.widget == Widget::Dropdown {
                    (0..p.entries())
                        .map(|_| Entry {
                            obj: alloc(),
                            listed: AtomicBool::new(false),
                            path: Mutex::new(None),
                        })
                        .collect()
                } else {
                    Vec::new()
                },
                open: AtomicBool::new(false),
                toggle: AtomicBool::new(false),
                dirty: AtomicBool::new(false),
                disabled: AtomicBool::new(false),
                unavailable: AtomicU64::new(0),
            })
            .collect();
        let mut by_obj: Vec<(usize, usize, Part)> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            by_obj.push((r.obj, i, Part::Own));
            by_obj.extend(
                r.entries
                    .iter()
                    .enumerate()
                    .map(|(n, e)| (e.obj, i, Part::Entry(n))),
            );
        }
        by_obj.sort_unstable_by_key(|&(o, _, _)| o);
        let mut keys = vec![joaat(plan::TAB_HEADING)];
        keys.extend(Section::ALL.map(Section::key));
        for r in &rows {
            keys.push(r.plan.label);
            keys.push(r.plan.about);
            if kinds.disabled_rows && !r.plan.needs.is_empty() {
                keys.push(r.plan.reason);
            }
            match r.plan.widget {
                Widget::Stepper => {
                    keys.extend((0..r.plan.entries() as u32).map(|n| r.plan.values + n))
                }
                Widget::Dropdown => {
                    keys.extend((0..r.plan.entries() as u32).map(|n| r.plan.values + n));
                    keys.extend((0..r.plan.entries()).map(|n| r.plan.head_key(n)));
                }
                _ => {}
            }
        }
        let texts = Texts::new(keys);
        texts.set(joaat(plan::TAB_HEADING), text::intern("VODKA"));
        for s in Section::ALL {
            texts.set(s.key(), text::intern(s.heading()));
        }
        for r in &rows {
            texts.set(r.plan.label, text::intern(&rows::label_text(&r.plan)));
            if kinds.disabled_rows && !r.plan.needs.is_empty() {
                texts.set(r.plan.reason, text::intern(&rows::reason_text(&r.plan)));
            }
        }
        let menu = Menu {
            t,
            base,
            rows,
            kinds,
            by_obj,
            texts,
            tab: joaat(plan::TAB),
            heading: joaat(plan::TAB_HEADING),
            vtables,
            off: AtomicBool::new(false),
            seen: AtomicU64::new(u64::MAX),
            said: Default::default(),
            left_out: Mutex::new(Vec::new()),
        };
        menu.refresh_texts(&larp_hle::settings::listed());
        menu
    }

    /// The row an object of ours is of, and which of its objects it is.
    fn part_at(&self, obj: usize) -> Option<(&Row, Part)> {
        let i = self
            .by_obj
            .binary_search_by_key(&obj, |&(o, _, _)| o)
            .ok()?;
        let (_, row, part) = self.by_obj[i];
        Some((&self.rows[row], part))
    }

    /// The object of `part` of row `r`, its address, and whether the
    /// title lists it.
    fn part_obj(&self, r: &Row, part: Part) -> Option<(Obj, usize)> {
        let at = match part {
            Part::Own => r.obj,
            Part::Entry(n) => r.entries.get(n)?.obj,
        };
        let l = &self.t.layout;
        // SAFETY: ours, 16-aligned, at least this size, for the process (leaked).
        Some((
            unsafe { Obj::new(at, l.row_size_switch.max(l.row_size_number)) },
            at,
        ))
    }

    /// The binding path slot 9 last gave `part` of row `r`.
    fn part_path(r: &Row, part: Part) -> &Mutex<Option<Vec<u64>>> {
        match part {
            Part::Entry(n) if n < r.entries.len() => &r.entries[n].path,
            _ => &r.path,
        }
    }

    /// The state the object `part` of row `r` is in: a row of no use is
    /// disabled (1); a list's entry is hidden (2) while the list is closed,
    /// disabled where the menus leave it out.
    fn state_of(&self, r: &Row, part: Part) -> u8 {
        match part {
            Part::Own => u8::from(r.disabled.load(Ordering::Acquire)),
            Part::Entry(n) => rows::entry_state(
                r.open.load(Ordering::Acquire),
                r.disabled.load(Ordering::Acquire),
                r.unavailable.load(Ordering::Acquire) >> n & 1 == 1,
            ),
        }
    }

    /// Whether row `r` is of use, by the options' numbers in `listings`
    /// (always, while rows cannot be shown disabled).
    fn of_use(&self, r: &Row, listings: &[Listing]) -> bool {
        !self.kinds.disabled_rows
            || plan::of_use(r.plan.needs, |key| {
                listings
                    .iter()
                    .find(|l| l.def.key == key)
                    .and_then(|l| l.value)
            })
    }

    /// What a list's rows show for option `l`: the entry it holds (its
    /// first row's label) and its entries' radios.
    fn list_entry(&self, r: &Row, l: &Listing) -> usize {
        rows::entry_of(&r.plan, r.state.current(&r.plan, l))
    }

    fn is_off(&self) -> bool {
        self.off.load(Ordering::Acquire)
    }

    /// The rows are off for the run, for `why`.
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            tracing::warn!("native menu: {why}; the tab's rows are off for this run");
        }
    }

    /// Says `what` the first time only (`which` of [`Menu::said`]).
    fn once(&self, which: usize, what: impl FnOnce() -> String) {
        if !self.said[which].swap(true, Ordering::AcqRel) {
            tracing::warn!("native menu: {}", what());
        }
    }

    fn presenter(&self) -> Option<usize> {
        peek::<usize>(self.base + self.t.presenter).filter(|&p| p != 0)
    }

    /// The texts that follow the values: descriptions and the entries.
    fn refresh_texts(&self, listings: &[Listing]) {
        for r in &self.rows {
            let Some(l) = listings.iter().find(|l| l.def.key == r.plan.def.key) else {
                continue;
            };
            self.texts
                .set(r.plan.about, text::intern(&rows::about_text(&r.plan, l)));
            match r.plan.widget {
                Widget::Stepper => {
                    for n in 0..r.plan.entries() {
                        self.texts.set(
                            r.plan.values + n as u32,
                            text::intern(&rows::entry_text(l, n)),
                        );
                    }
                }
                Widget::Dropdown => {
                    for n in 0..r.plan.entries() {
                        self.texts.set(
                            r.plan.values + n as u32,
                            text::intern(&rows::listed_text(&r.plan, l, n)),
                        );
                        self.texts.set(
                            r.plan.head_key(n),
                            text::intern(&rows::head_text(&r.plan, l, n)),
                        );
                    }
                    // Entry 0 is `default`, entry `i + 1` choice `i`.
                    let mask = l
                        .hidden
                        .iter()
                        .filter(|&&i| i + 1 < 64)
                        .fold(0u64, |m, &i| m | 1 << (i + 1));
                    r.unavailable.store(mask, Ordering::Release);
                }
                _ => {}
            }
        }
    }

    /// Whether row `r` is shown now: no variable fixes it (decided when its
    /// tab is built, never while it is shown: the title's list does not take
    /// a row coming or going in a tab of ours). An option whose change waits
    /// for the next start is a row as in F10: the change is saved, the row
    /// shows the value saved, its description says when it takes effect.
    fn shown(l: &Listing) -> bool {
        l.fixed_by.is_none()
    }

    /// After the title's tab list build for `presenter`: our tab after the
    /// title's, through the title's own add.
    fn add_tab(&self, presenter: usize) {
        if self.is_off() {
            return;
        }
        let l = &self.t.layout;
        if self.presenter() != Some(presenter) {
            self.once(0, || format!("the tab list was built for {presenter:#x}, not the open menu's presenter: no tab added"));
            return;
        }
        let list = presenter + l.presenter_tabs;
        let (Some(cap), Some(count), Some(items)) = (
            peek::<u32>(list + l.tabs_capacity),
            peek::<u32>(list + l.tabs_count),
            peek::<usize>(list + l.tabs_items),
        ) else {
            return self.turn_off("the menu's tab list cannot be read");
        };
        if count > cap || cap > 256 || (count > 0 && !plausible(items)) {
            return self.turn_off(&format!(
                "the menu's tab list reads as {count} of {cap} at {items:#x}"
            ));
        }
        for i in 0..count as usize {
            match peek::<usize>(items + 8 * i)
                .filter(|&it| plausible(it))
                .and_then(|it| peek::<u32>(it + l.tab_id))
            {
                Some(id) if id == self.tab => return,
                Some(_) => {}
                None => return self.turn_off("a tab of the menu's list cannot be read"),
            }
        }
        if count >= MOST_TABS {
            return self.once(1, || {
                format!("the menu has {count} tabs already: no tab added")
            });
        }
        self.refresh_texts(&larp_hle::settings::listed());
        let id = self.tab;
        // SAFETY: the title's add, compared with the table (`image::check`),
        // with its own arguments, on the thread that builds the list (the
        // title calls it there itself); `id` outlives the call.
        unsafe {
            let add: extern "system" fn(usize, *const u32, u32, u32, u32) =
                std::mem::transmute(self.base + self.t.add_tab.rva);
            add(presenter, &id, id, self.heading, self.t.keys.layout_default);
        }
        if peek::<u32>(list + l.tabs_count) != Some(count + 1) {
            self.turn_off("the title's add did not add the tab");
        }
    }

    /// Before the title finishes the sections of a tab's build: if it is
    /// ours, our rows in its sections.
    fn append(&self, builder: usize) {
        if self.is_off() {
            return;
        }
        let l = &self.t.layout;
        let Some(presenter) = self.presenter() else {
            return;
        };
        if builder != presenter + l.presenter_builder {
            return self.once(2, || {
                format!("sections finished for builder {builder:#x}, not the open menu's")
            });
        }
        if peek::<u32>(builder + l.builder_tab) != Some(self.tab) {
            return;
        }
        let listings = larp_hle::settings::listed();
        self.refresh_texts(&listings);
        self.seen.store(revision(), Ordering::Release);
        self.say_left_out(&listings);
        let mut listed = 0usize;
        for section in Section::ALL {
            let mine: Vec<(&Row, &Listing)> = self
                .rows
                .iter()
                .filter(|r| r.plan.section == section)
                .filter_map(|r| {
                    listings
                        .iter()
                        .find(|l| l.def.key == r.plan.def.key)
                        .map(|l| (r, l))
                })
                .filter(|(_, l)| Self::shown(l))
                .collect();
            if mine.is_empty() {
                continue;
            }
            let (Some(count), Some(cap)) = (
                peek::<u32>(builder + l.builder_sections_count),
                peek::<u32>(builder + l.builder_sections_capacity),
            ) else {
                return self.turn_off("the builder's sections cannot be read");
            };
            if count > cap || cap > MOST_SECTIONS {
                return self.turn_off(&format!("the builder's sections read as {count} of {cap}"));
            }
            let wanted = [section.key(), section.priority()];
            // SAFETY: the title's section get, compared with the table, with
            // the builder it is finishing, on its thread; `wanted` outlives it.
            let s = unsafe {
                let get: extern "system" fn(usize, *const [u32; 2]) -> usize =
                    std::mem::transmute(self.base + self.t.section_get.rva);
                get(builder, &wanted)
            };
            if !plausible(s) || peek::<u32>(s + l.section_key) != Some(section.key()) {
                return self.turn_off(&format!(
                    "the section got for {:#010x} is {s:#x}",
                    section.key()
                ));
            }
            for (r, listing) in mine {
                // A list is built closed; whether the option is of use, as
                // the settings say now.
                r.open.store(false, Ordering::Release);
                r.toggle.store(false, Ordering::Release);
                r.disabled
                    .store(!self.of_use(r, &listings), Ordering::Release);
                let parts = std::iter::once(Part::Own).chain((0..r.entries.len()).map(Part::Entry));
                for part in parts {
                    let flag = match part {
                        Part::Own => &r.listed,
                        Part::Entry(n) => &r.entries[n].listed,
                    };
                    // Taken by exchange: an object is appended once,
                    // whichever thread finishes a build.
                    if flag
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        self.once(3, || {
                            format!(
                                "the row of {} is still listed from an earlier build: not listed again",
                                r.plan.def.key
                            )
                        });
                        continue;
                    }
                    let (Some(mut cap), Some(count)) = (peek::<u32>(s), peek::<u32>(s + 4)) else {
                        flag.store(false, Ordering::Release);
                        return self.turn_off("a section's rows cannot be read");
                    };
                    if count > cap || cap > MOST_ROWS {
                        flag.store(false, Ordering::Release);
                        return self
                            .turn_off(&format!("a section's rows read as {count} of {cap}"));
                    }
                    if count == cap {
                        // The title's own growth: half again, at least one.
                        let want = cap + (cap / 2).max(1);
                        // SAFETY: the title's array growth, compared with
                        // the table, on the section's `{capacity, count,
                        // rows}`, as the title's row append calls it on
                        // this thread.
                        unsafe {
                            let grow: extern "system" fn(usize, u32) =
                                std::mem::transmute(self.base + self.t.array_grow.rva);
                            grow(s, want);
                        }
                        cap = peek::<u32>(s).unwrap_or(0);
                        if cap < want {
                            flag.store(false, Ordering::Release);
                            return self.turn_off("a section's rows did not grow");
                        }
                    }
                    let Some(items) = peek::<usize>(s + 8).filter(|&p| plausible(p)) else {
                        flag.store(false, Ordering::Release);
                        return self.turn_off("a section has no rows array");
                    };
                    let Some((obj, at)) = self.part_obj(r, part) else {
                        continue;
                    };
                    self.lay_out(r, part, obj, listing);
                    *Self::part_path(r, part)
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    // SAFETY: the section's rows array was read above with
                    // room for one more (`count < cap`), 8-aligned
                    // (`plausible`); its count follows, as the title's own
                    // append writes them, on this thread.
                    unsafe {
                        poke64(items + 8 * count as usize, at as u64);
                        poke32(s + 4, count + 1);
                    }
                    if part == Part::Own {
                        listed += 1;
                    }
                }
            }
        }
        let lists = self
            .rows
            .iter()
            .filter(|r| !r.entries.is_empty() && r.listed.load(Ordering::Acquire))
            .count();
        let disabled = self
            .rows
            .iter()
            .filter(|r| r.listed.load(Ordering::Acquire) && r.disabled.load(Ordering::Acquire))
            .count();
        println!(
            "native menu    the VODKA tab built: {listed} rows ({lists} lists, {disabled} disabled while of no use)"
        );
    }

    /// Object `part` of row `r` as a build lists it: its start, state and
    /// numbers for option `l`.
    fn lay_out(&self, r: &Row, part: Part, obj: Obj, l: &Listing) {
        let lay = &self.t.layout;
        let state = self.state_of(r, part);
        if r.plan.widget != Widget::Dropdown {
            rows::init(obj, lay, &self.t.keys, &r.plan, self.vtables_of(r.class));
            self.set_disabled_fields(obj, &r.plan, state);
            rows::write_numbers(obj, lay, r.class, r.state.current(&r.plan, l));
            return;
        }
        let d = &self.t.dropdown;
        let entry = self.list_entry(r, l);
        let (name, priority, on) = match part {
            Part::Own => (r.plan.head_key(entry), r.plan.priority, false),
            Part::Entry(n) => (
                r.plan.values + n as u32,
                r.plan.priority - 1 - n as u32,
                n == entry,
            ),
        };
        rows::init_listed(
            obj,
            lay,
            &self.t.keys,
            &r.plan,
            self.vtables_of(Class::Switch),
            d.radio_toggle,
            name,
            priority,
            state,
        );
        if part == Part::Own {
            self.set_disabled_fields(obj, &r.plan, state);
        }
        rows::write_numbers(obj, lay, Class::Switch, rows::radio(on));
    }

    /// A row's state and `Enabled` bytes, and the key of why it is
    /// disabled (where rows can be shown disabled).
    fn set_disabled_fields(&self, obj: Obj, row: &plan::Row, state: u8) {
        let lay = &self.t.layout;
        obj.put8(lay.row_state, state);
        obj.put8(lay.row_enabled, u8::from(state != 1));
        if self.kinds.disabled_rows && !row.needs.is_empty() {
            obj.put32(self.t.disabled_rows.row_reason, row.reason);
        }
    }

    /// The rows a build of the tab leaves out (the options a variable fixes
    /// in this run) and why: one line when that differs from the last
    /// build's.
    fn say_left_out(&self, listings: &[Listing]) {
        let out: Vec<(&Row, &Listing)> = self
            .rows
            .iter()
            .filter_map(|r| {
                listings
                    .iter()
                    .find(|l| l.def.key == r.plan.def.key)
                    .map(|l| (r, l))
            })
            .filter(|(_, l)| !Self::shown(l))
            .collect();
        let keys: Vec<&'static str> = out.iter().map(|(r, _)| r.plan.def.key).collect();
        let mut said = self.left_out.lock().unwrap_or_else(|e| e.into_inner());
        if *said == keys {
            return;
        }
        *said = keys;
        let why: Vec<String> = out
            .iter()
            .map(|(r, l)| match l.fixed_by {
                Some(var) => format!("{} (fixed by {var})", r.plan.def.key),
                None => r.plan.def.key.to_owned(),
            })
            .collect();
        println!(
            "native menu    left out of the VODKA tab in this run: {}",
            if why.is_empty() {
                "none".to_owned()
            } else {
                why.join(", ")
            }
        );
    }

    /// At the open menu's update: values changes of ours made current go
    /// into the menu's copies of the block; rows whose value changed
    /// elsewhere (F10, the file, a refused change) show it. A row whose
    /// player's change the apply thread has not given yet keeps showing that
    /// change (the apply thread's answer moves the revision again). A row
    /// whose option became of use or of no use shows it (only its `Enabled`
    /// changes: the list's items stay). Lists open and close
    /// ([`Menu::lists`]); true when the list of items is to be laid out
    /// again (the title's update does that, [`Menu::window_step`] after it).
    fn update(&self, presenter: usize) -> bool {
        if self.is_off() {
            return false;
        }
        self.keep_copies(presenter);
        if self.presenter() != Some(presenter) {
            return false;
        }
        let now = revision();
        if self.seen.load(Ordering::Acquire) != now {
            self.seen.store(now, Ordering::Release);
            self.show_values(&larp_hle::settings::listed());
        }
        self.lists(presenter)
    }

    fn show_values(&self, listings: &[Listing]) {
        self.refresh_texts(listings);
        for r in self
            .rows
            .iter()
            .filter(|r| r.listed.load(Ordering::Acquire))
        {
            let Some(l) = listings.iter().find(|l| l.def.key == r.plan.def.key) else {
                continue;
            };
            let disabled = !self.of_use(r, listings);
            if r.disabled.swap(disabled, Ordering::AcqRel) != disabled {
                println!(
                    "native menu    {}: {}",
                    r.plan.def.key,
                    if disabled {
                        "disabled (of no use now)"
                    } else {
                        "enabled again"
                    }
                );
                self.show_state(r, Part::Own);
            }
            if r.state.pending() {
                continue;
            }
            if r.plan.widget == Widget::Dropdown {
                self.push_list(r, self.list_entry(r, l));
                continue;
            }
            let shown = r.state.current(&r.plan, l);
            // By the row's bytes: a float row's f32 is never the f64 it came from.
            let held = rows::read_value(self.obj(r), &self.t.layout, r.class);
            if rows::bits(r.class, held) != rows::bits(r.class, shown.value) {
                self.push(r, shown);
            }
        }
    }

    /// The object `part` of row `r` in the state it is to be in: its state
    /// byte, and its `Enabled` pushed where it changed.
    fn show_state(&self, r: &Row, part: Part) {
        let Some((obj, at)) = self.part_obj(r, part) else {
            return;
        };
        let lay = &self.t.layout;
        let state = self.state_of(r, part);
        obj.put8(lay.row_state, state);
        self.push_field(
            r,
            part,
            at + lay.row_enabled,
            self.t.keys.enabled,
            Bits::U8(u8::from(state != 1)),
        );
    }

    /// The lists at the open menu's update: a press on a list's first row
    /// opens or closes it, and an entry picked shows on the list's rows
    /// ([`Menu::open_close`] for which). True when a list opened or closed:
    /// its entry rows came or went, and the title is asked to lay the list
    /// out again (its own flag, which its update then reads).
    fn lists(&self, presenter: usize) -> bool {
        if !self.kinds.dropdowns {
            return false;
        }
        for r in self
            .listed_lists()
            .filter(|r| r.dirty.swap(false, Ordering::AcqRel))
        {
            if let Some(l) = larp_hle::settings::option(r.plan.def.key) {
                self.push_list(r, self.list_entry(r, &l));
            }
        }
        let open = self.listed_lists().any(|r| r.open.load(Ordering::Acquire));
        let toggled = self
            .listed_lists()
            .any(|r| r.toggle.load(Ordering::Acquire));
        let focus = if open || toggled {
            self.focused(presenter)
        } else {
            None
        };
        let relayout = self.open_close(focus);
        if !relayout {
            return false;
        }
        let at = presenter + self.t.layout.presenter_relayout;
        if peek::<u8>(at).is_none() {
            self.turn_off("the menu's layout flag cannot be read");
            return false;
        }
        // SAFETY: a byte of the open menu's presenter (the table's offset,
        // compared with the code that reads it), just read; the title's own
        // request for a layout writes the same byte so.
        unsafe { std::sync::atomic::AtomicU8::from_ptr(at as *mut u8) }.store(1, Ordering::Release);
        true
    }

    /// The lists listed in the tab now.
    fn listed_lists(&self) -> impl Iterator<Item = &Row> {
        self.rows
            .iter()
            .filter(|r| !r.entries.is_empty() && r.listed.load(Ordering::Acquire))
    }

    /// Which lists are open after this update (`rows::lists_open`): a press
    /// on a list's first row opens or closes it, and opening one closes the
    /// others; a list closes when its option became of no use or the focus
    /// is on no row of it (`focus`: the row of ours and its object the
    /// focus is on). The title keeps the focus on the row it is on when
    /// items before it come or go: its refresh at a focus change keeps that
    /// row's path, its realise of the window finds the row by it again and
    /// its recount focuses it there. Only the state bytes are written here
    /// (the rows' slot 8 reads them so); a list's entry rows are made anew
    /// when they are shown, and push their `Enabled` then (slot 9). True
    /// when one opened or closed.
    fn open_close(&self, focus: Option<(usize, Part)>) -> bool {
        let lists: Vec<&Row> = self.listed_lists().collect();
        let now: Vec<rows::ListNow> = lists
            .iter()
            .map(|r| rows::ListNow {
                open: r.open.load(Ordering::Acquire),
                toggled: r.toggle.swap(false, Ordering::AcqRel),
                disabled: r.disabled.load(Ordering::Acquire),
            })
            .collect();
        let at = focus.and_then(|(i, _)| lists.iter().position(|r| r.index == i));
        let mut changed = false;
        for ((r, was), want) in lists.iter().zip(&now).zip(rows::lists_open(&now, at)) {
            if want == was.open {
                continue;
            }
            r.open.store(want, Ordering::Release);
            for n in 0..r.entries.len() {
                if let Some((obj, _)) = self.part_obj(r, Part::Entry(n)) {
                    obj.put8(self.t.layout.row_state, self.state_of(r, Part::Entry(n)));
                }
            }
            println!(
                "native menu    {}: the list {}",
                r.plan.def.key,
                if want { "opened" } else { "closed" }
            );
            changed = true;
        }
        changed
    }

    /// Slot 8 of object `row`: its state byte as the title's rows write
    /// theirs, and whether it is shown (state not 2). Only the state: its
    /// `Enabled` changes only through the title's push (`show_state`,
    /// `push_flags`), whose notice goes out only when the byte it finds
    /// differs, so a byte written here first would keep the widget as it
    /// was.
    fn condition(&self, row: usize) -> u8 {
        let Some((r, part)) = self.part_at(row) else {
            return 1;
        };
        let state = self.state_of(r, part);
        if let Some((obj, _)) = self.part_obj(r, part) {
            obj.put8(self.t.layout.row_state, state);
        }
        u8::from(state != 2)
    }

    /// The player gave object `part` of row `r` the value `value` (the
    /// title wrote it): the option's choice it stands for is recorded and
    /// shown, and the apply thread gives it to the settings. A row disabled
    /// takes no change (its value is shown again); a list's rows change
    /// only by a press. Whether the change was taken.
    fn player(&self, r: &Row, part: Part, value: f64) -> bool {
        if self.is_off() || part != Part::Own || r.plan.widget == Widget::Dropdown {
            return false;
        }
        if r.disabled.load(Ordering::Acquire) {
            if let Some(l) = larp_hle::settings::option(r.plan.def.key) {
                self.push(r, r.state.current(&r.plan, &l));
            }
            return false;
        }
        let (shown, queue) = r.state.player(&r.plan, value);
        self.choose(r, shown, queue);
        true
    }

    /// The row of ours the open menu's focus is on, and which of its
    /// objects (the title's own lookup of the focused item).
    fn focused(&self, presenter: usize) -> Option<(usize, Part)> {
        let lay = &self.t.layout;
        let index = peek::<u32>(presenter + lay.presenter_focus)?;
        let (mut row, mut section, mut out) = (0usize, 0usize, 0i32);
        // SAFETY: the title's focused-row lookup (compared with the table),
        // on the open menu's builder with the menu's own focus, as the
        // title's recount and radio press call it; the outs are ours.
        let found = unsafe {
            let f: extern "system" fn(usize, u32, *mut usize, *mut usize, *mut i32) -> u8 =
                std::mem::transmute(self.base + self.t.dropdown.focused_row.rva);
            f(
                presenter + lay.presenter_builder,
                index,
                &mut row,
                &mut section,
                &mut out,
            )
        };
        if found == 0 {
            return None;
        }
        let (r, part) = self.part_at(row)?;
        Some((r.index, part))
    }

    /// A press on a radio row of our tab: on a list's first row it asks the
    /// list to open or close; on an entry row it picks that entry (given to
    /// the settings by the apply thread, shown at the next update). A row
    /// disabled, or any other row, takes the press and does nothing.
    fn press(&self, presenter: usize) {
        if self.is_off() {
            return;
        }
        if let Some((i, part)) = self.focused(presenter) {
            self.press_at(i, part);
        }
    }

    /// A press on object `part` of row `i`; whether it was taken (a list's
    /// row, shown and not disabled).
    fn press_at(&self, i: usize, part: Part) -> bool {
        let Some(r) = self.rows.get(i) else {
            return false;
        };
        if r.plan.widget != Widget::Dropdown || self.state_of(r, part) != 0 {
            return false;
        }
        match part {
            Part::Own => r.toggle.store(true, Ordering::Release),
            Part::Entry(n) => {
                let (_, queue) = r.state.choose(&r.plan, n.checked_sub(1));
                if queue && !apply::queue(r.index) {
                    apply::give_up(&r.state);
                }
                r.dirty.store(true, Ordering::Release);
            }
        }
        true
    }

    /// After the title's update laid the list out again for a list of ours:
    /// where its window starts at the first item and does not end where the
    /// list's items do, the title kept the window it had (its recount moves
    /// a window only where the focus needs it), so items that came are not
    /// made and items that went are still drawn. The window is set again as
    /// the recount itself sets one that moves: the items freed (as the
    /// menu's close frees them where the list shrank), the count, the
    /// window from the first item, the UI told.
    fn window_step(&self, presenter: usize) {
        let d = &self.t.dropdown;
        let list = presenter + self.t.layout.presenter_builder;
        let (Some(first), Some(end), Some(count), Some(flag)) = (
            peek::<u32>(list + d.list_first),
            peek::<u32>(list + d.list_end),
            peek::<u32>(list + d.list_count),
            peek::<u8>(presenter + self.t.layout.presenter_relayout),
        ) else {
            return;
        };
        let Some(reset) = rows::window_to_set(first, end, count, flag, d.window_items) else {
            return;
        };
        // SAFETY: the list functions the title's recount calls in this
        // order on this list (compared with the table), on the thread of the
        // open menu's update that just laid it out.
        unsafe {
            let free: extern "system" fn(usize) = std::mem::transmute(
                self.base
                    + if reset {
                        d.reset_realized.rva
                    } else {
                        d.free_realized.rva
                    },
            );
            let set_count: extern "system" fn(usize, u32) =
                std::mem::transmute(self.base + d.list_set_count.rva);
            let window: extern "system" fn(usize, u32, u32, u8, u32) =
                std::mem::transmute(self.base + d.list_window.rva);
            let notify: extern "system" fn(usize) =
                std::mem::transmute(self.base + d.list_notify.rva);
            free(list);
            set_count(list, count);
            window(list, 0, d.window_items, 0, 0);
            notify(list);
        }
        println!(
            "native menu    the list's window set again: {count} items (it ended at {end}{})",
            if reset { "; its items freed" } else { "" }
        );
    }

    /// The fields changes of ours made current (on the native rows, in F10,
    /// F7) into both of the open menu's copies of the settings block
    /// (`larp_hle::settings::keep_copies_in_step`): the working copy its
    /// close compares with the current block and commits, and the open copy
    /// the player's discard puts back and sets. Neither then carries an
    /// older value of ours back, and a change of ours alone leaves no
    /// difference for the close to find.
    fn keep_copies(&self, presenter: usize) {
        if !larp_hle::settings::copies_waiting() || self.presenter() != Some(presenter) {
            return;
        }
        let l = &self.t.layout;
        let copies = [
            presenter + l.presenter_working,
            presenter + l.presenter_at_open,
        ];
        // Both whole blocks readable (so mapped) before any field is written.
        let mut probe = vec![0u8; BLOCK_SIZE];
        if copies
            .iter()
            .any(|&c| !crate::image::read_into(c, &mut probe))
        {
            return self.turn_off("the menu's copy of the settings cannot be read");
        }
        // SAFETY: two settings blocks inside the open menu's presenter
        // (offsets of the table, checked against the image), just read; the
        // title writes the same copies on its side, field by field as this.
        let kept =
            unsafe { larp_hle::settings::keep_copies_in_step(&copies.map(|c| c as *mut u8)) };
        if kept.is_empty() {
            return;
        }
        let kept: Vec<String> = kept
            .iter()
            .map(|a| format!("{}={}", a.key, a.text))
            .collect();
        println!(
            "native menu    the game's menu copies now hold: {} (a change of VODKA's)",
            kept.join(", ")
        );
    }

    /// The row's object, field by field.
    fn obj(&self, r: &Row) -> Obj {
        let l = &self.t.layout;
        // SAFETY: ours, 16-aligned, at least this size, for the process (leaked).
        unsafe { Obj::new(r.obj, l.row_size_switch.max(l.row_size_number)) }
    }

    fn vtables_of(&self, class: Class) -> [usize; 3] {
        let v = self.vtables[match class {
            Class::Switch => 0,
            Class::Whole => 1,
            Class::Float => 2,
        }];
        [v, self.vtables[3], self.vtables[4]]
    }

    /// Row `r` shows `s`: through the title's push of its class with the
    /// binding path slot 9 gave the row, which also tells the bound widgets;
    /// written straight into it while it has no path or the binding system
    /// is not there (the push would then write nothing).
    fn push(&self, r: &Row, s: rows::Shown) {
        if r.plan.widget == Widget::Dropdown {
            // At the next update, from the title's thread that runs it.
            r.dirty.store(true, Ordering::Release);
            return;
        }
        let l = &self.t.layout;
        let path = r.path.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let bindings = peek::<usize>(self.base + self.t.bind_system).unwrap_or(0);
        let (Some(mut path), true) = (path, bindings != 0) else {
            rows::write_numbers(self.obj(r), l, r.class, s);
            return;
        };
        // The copy's data pointer is the copy's own elements.
        path[0] = path.as_ptr() as u64 + l.path_elements as u64;
        let at = path.as_mut_ptr() as usize;
        for (off, member, bits) in rows::bound(l, &self.t.keys, r.class, s) {
            let field = r.obj + off;
            // SAFETY: the title's push of the row's class (compared with the
            // table), on the UI side where it pushes its own rows' values,
            // with a field of our row and a binding path of ours laid out as
            // the title's (checked in `row_notify`; the push appends the
            // member to it and takes it off again).
            unsafe {
                match r.class {
                    Class::Switch => {
                        let f: extern "system" fn(usize, u8, usize, u32) =
                            std::mem::transmute(self.base + self.t.push_u8.rva);
                        f(field, bits as u8, at, member);
                    }
                    Class::Whole => {
                        let f: extern "system" fn(usize, u32, usize, u32) =
                            std::mem::transmute(self.base + self.t.push_u32.rva);
                        f(field, bits, at, member);
                    }
                    Class::Float => {
                        let f: extern "system" fn(usize, f32, usize, u32) =
                            std::mem::transmute(self.base + self.t.push_f32.rva);
                        f(field, f32::from_bits(bits), at, member);
                    }
                }
            }
        }
    }

    /// Pushes `v` into field `field` of object `part` of row `r` through the
    /// title's push of its width with the binding path slot 9 gave that
    /// object, which also tells the bound widgets; written straight into it
    /// while it has no path or the binding system is not there.
    fn push_field(&self, r: &Row, part: Part, field: usize, member: u32, v: Bits) {
        let l = &self.t.layout;
        let path = Self::part_path(r, part)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let bindings = peek::<usize>(self.base + self.t.bind_system).unwrap_or(0);
        let Some((obj, at)) = self.part_obj(r, part) else {
            return;
        };
        let (Some(mut path), true) = (path, bindings != 0) else {
            match v {
                Bits::U8(b) => obj.put8(field - at, b),
                Bits::U32(b) => obj.put32(field - at, b),
            }
            return;
        };
        path[0] = path.as_ptr() as u64 + l.path_elements as u64;
        let p = path.as_mut_ptr() as usize;
        // SAFETY: the title's push of the field's width (compared with the
        // table), on the UI side where it pushes its own rows' values, with
        // a field of our row object and a binding path of ours laid out as
        // the title's (checked in `row_notify`; the push appends the member
        // to it and takes it off again).
        unsafe {
            match v {
                Bits::U8(b) => {
                    let f: extern "system" fn(usize, u8, usize, u32) =
                        std::mem::transmute(self.base + self.t.push_u8.rva);
                    f(field, b, p, member);
                }
                Bits::U32(b) => {
                    let f: extern "system" fn(usize, u32, usize, u32) =
                        std::mem::transmute(self.base + self.t.push_u32.rva);
                    f(field, b, p, member);
                }
            }
        }
    }

    /// A list's rows show `entry`: its first row's label names it, the
    /// entry rows' radios mark it.
    fn push_list(&self, r: &Row, entry: usize) {
        let l = &self.t.layout;
        let k = &self.t.keys;
        self.push_field(
            r,
            Part::Own,
            r.obj + l.row_name,
            self.t.dropdown.name,
            Bits::U32(r.plan.head_key(entry)),
        );
        for (n, e) in r.entries.iter().enumerate() {
            self.push_field(
                r,
                Part::Entry(n),
                e.obj + l.row_value,
                k.value,
                Bits::U8(u8::from(n == entry)),
            );
        }
    }

    /// Pushes the `Enabled` and `CanRestoreDefault` of object `part` of row
    /// `r` as the title's slot 9 does first (`Enabled` while its state is
    /// not 1; `CanRestoreDefault` 0). So on our tab the title's RESTORE
    /// DEFAULT prompt is dim and its key does nothing (live check of
    /// 2026-12-13: Space on a VODKA row, no line, the row and the file
    /// unchanged); the restore detours below are not reached there.
    /// Lighting the prompt is future work.
    fn push_flags(&self, r: &Row, part: Part) {
        let Some((obj, at)) = self.part_obj(r, part) else {
            return;
        };
        let l = &self.t.layout;
        let enabled = u8::from(obj.get8(l.row_state) != 1);
        self.push_field(
            r,
            part,
            at + l.row_can_restore,
            self.t.keys.can_restore,
            Bits::U8(0),
        );
        self.push_field(
            r,
            part,
            at + l.row_enabled,
            self.t.keys.enabled,
            Bits::U8(enabled),
        );
    }

    /// Whether `path` is a binding path laid out as the title's: its data
    /// pointer at its own elements, its length its count, room for the
    /// member a push appends.
    fn path_ok(&self, path: usize) -> Option<Vec<u64>> {
        let l = &self.t.layout;
        let data = peek::<usize>(path)?;
        let len = peek::<u64>(path + l.path_length)?;
        let count = peek::<i32>(path + l.path_count)?;
        let fits = count > 0
            && (count as usize) < l.path_capacity
            && len == count as u64
            && data == path + l.path_elements;
        if !fits {
            return None;
        }
        let mut copy = vec![0u64; l.path_size.div_ceil(8)];
        // SAFETY: a `Vec<u64>` viewed as its bytes to be filled.
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(copy.as_mut_ptr().cast::<u8>(), l.path_size) };
        crate::image::read_into(path, bytes).then_some(copy)
    }

    /// `pick` is asked for on row `r` (the player's change, or a restore
    /// prompt's `default`): shown at once, and given to the settings by the
    /// apply thread.
    fn choose(&self, r: &Row, shown: rows::Shown, queue: bool) {
        self.push(r, shown);
        if queue && !apply::queue(r.index) {
            apply::give_up(&r.state);
            if let Some(l) = larp_hle::settings::option(r.plan.def.key) {
                self.push(r, r.state.current(&r.plan, &l));
            }
        }
    }

    /// Whether the tab the menu at `presenter` shows is ours (`None`: its
    /// builder cannot be read).
    fn our_tab_shown(&self, presenter: usize) -> Option<bool> {
        let l = &self.t.layout;
        peek::<u32>(presenter + l.presenter_builder + l.builder_tab).map(|id| id == self.tab)
    }

    /// RESTORE DEFAULT on our tab: the focused row to `default` (not reached
    /// while the prompt is dim, `push_flags`).
    fn restore_focused(&self, presenter: usize) {
        if self.is_off() {
            return;
        }
        let l = &self.t.layout;
        let found = peek::<u32>(presenter + l.presenter_focus)
            .and_then(|focus| focused_row(l, presenter + l.presenter_builder, focus));
        match found.and_then(|row| self.part_at(row)) {
            Some((r, Part::Own)) if r.listed.load(Ordering::Acquire) => {
                let (shown, queue) = r.state.choose(&r.plan, None);
                self.choose(r, shown, queue);
            }
            _ => self.once(5, || {
                "RESTORE DEFAULT on the VODKA tab found no row of its own focused: nothing restored"
                    .to_owned()
            }),
        }
    }

    /// RESTORE ALL on our tab: every row listed to `default` (its prompt is
    /// dim there too, `push_flags`).
    fn restore_every(&self) {
        if self.is_off() {
            return;
        }
        for r in self
            .rows
            .iter()
            .filter(|r| r.listed.load(Ordering::Acquire))
        {
            let (shown, queue) = r.state.choose(&r.plan, None);
            self.choose(r, shown, queue);
        }
    }
}

/// The row the title's RESTORE DEFAULT walks to: the `focus`-th shown row
/// of the builder at `builder` (sections in the builder's order, those
/// with a shown row; rows whose state is not 2), as the title's walk counts
/// them. `None` where the builder's lists cannot be read or are too long to
/// be read right.
fn focused_row(l: &larp_game::hooks::MenuLayout, builder: usize, focus: u32) -> Option<usize> {
    let count = peek::<u32>(builder + l.builder_sections_count)?;
    let sections = peek::<usize>(builder + l.builder_sections)?;
    if count > MOST_SECTIONS || (count > 0 && !plausible(sections)) {
        return None;
    }
    let mut seen = 0u32;
    for i in 0..count as usize {
        let s = sections + i * l.section_size;
        if peek::<u8>(s + l.section_shown)? != 1 {
            continue;
        }
        let rows = peek::<u32>(s + 4)?;
        let items = peek::<usize>(s + 8)?;
        if rows > MOST_ROWS || (rows > 0 && !plausible(items)) {
            return None;
        }
        for j in 0..rows as usize {
            let row = peek::<usize>(items + 8 * j).filter(|&r| plausible(r))?;
            if peek::<u8>(row + l.row_state)? == 2 {
                continue;
            }
            if seen == focus {
                return Some(row);
            }
            seen += 1;
        }
    }
    None
}

// ---------------------------------------------------------------- detours
//
// Each runs our part under `GUARD` (`crate::guard`: a panic gives the
// answer named at the call and leaves the title's menu to the title for the
// rest of the run) and calls the title's function itself, outside it,
// exactly once, before or after our part as before.

/// Who answers a RESTORE prompt or a radio press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// The title's own: no tab of ours, or not ours shown.
    Theirs,
    /// Ours: our tab is shown.
    Ours,
    /// Neither: the shown tab cannot be read (the title's restore, or its
    /// radio visit, could reach rows of ours).
    Nothing,
}

/// The route by whether our tab is shown (`None`: no native menu, or for a
/// radio press no lists in this run; `Some(None)`: the shown tab not
/// readable).
fn route(our_tab: Option<Option<bool>>) -> Route {
    match our_tab {
        None | Some(Some(false)) => Route::Theirs,
        Some(Some(true)) => Route::Ours,
        Some(None) => Route::Nothing,
    }
}

/// The route of a prompt or press at `presenter` (`lists`: a radio press,
/// ours only in a run with lists), decided also while the guard is off (our
/// tab may still be shown after a panic); a panic in the decision gives
/// `Nothing`.
fn route_at(entry: &str, presenter: usize, lists: bool) -> Route {
    GUARD.always(entry, Route::Nothing, || {
        route(
            MENU.get()
                .filter(|m| !lists || m.kinds.dropdowns)
                .map(|m| m.our_tab_shown(presenter)),
        )
    })
}

/// In place of the text lookup: the title's, then ours for a key of ours it
/// has none for (fallback: the title's answer).
pub(crate) extern "system" fn text_resolve(ctx: usize, hash: u32, flag: usize) -> *const u8 {
    // SAFETY: the function as it was, with its own arguments.
    let original: extern "system" fn(usize, u32, usize) -> *const u8 =
        unsafe { std::mem::transmute(TEXT_RESOLVE.load(Ordering::Acquire)) };
    let found = original(ctx, hash, flag);
    GUARD.run("the text lookup", found, || {
        let Some(m) = MENU.get() else { return found };
        let (answer, theirs) = m
            .texts
            .answer(found, (m.base + m.t.text_missing) as *const u8, hash);
        if theirs {
            tracing::warn!(
                "native menu: the title has a text of its own for key {hash:#010x}: its text is shown there, not ours"
            );
        }
        answer
    })
}

/// In place of the tab list build: the title's tabs, then ours; the title's
/// menu has just made its copies of the current settings block to edit.
pub(crate) extern "system" fn tab_list_build(presenter: usize) {
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) =
        unsafe { std::mem::transmute(TAB_LIST_BUILD.load(Ordering::Acquire)) };
    original(presenter);
    GUARD.run("the tab list build", (), || {
        let Some(m) = MENU.get() else { return };
        // The copy the menu made at its open, as it holds it (its working
        // copy is made from it).
        let mut copy = vec![0u8; BLOCK_SIZE];
        let read = m.presenter() == Some(presenter)
            && crate::image::read_into(presenter + m.t.layout.presenter_at_open, &mut copy);
        larp_hle::settings::title_menu_opened(read.then_some(copy.as_slice()));
        m.add_tab(presenter);
    });
}

/// In place of the sections finish: our rows first, if the tab is ours.
pub(crate) extern "system" fn sections_finish(builder: usize, count: usize) -> u32 {
    GUARD.run("the sections finish", (), || {
        if let Some(m) = MENU.get() {
            m.append(builder);
        }
    });
    // SAFETY: the function as it was, with its own arguments.
    let original: extern "system" fn(usize, usize) -> u32 =
        unsafe { std::mem::transmute(SECTIONS_FINISH.load(Ordering::Acquire)) };
    original(builder, count)
}

/// In place of the open menu's update: values changed elsewhere and the
/// lists first (fallback: no layout asked), the list's window after the
/// title's update laid it out (fallback: left as the title left it).
pub(crate) extern "system" fn presenter_update(presenter: usize) {
    let relayout = GUARD.run("the presenter's update", false, || {
        MENU.get().is_some_and(|m| m.update(presenter))
    });
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) =
        unsafe { std::mem::transmute(PRESENTER_UPDATE.load(Ordering::Acquire)) };
    original(presenter);
    if relayout {
        GUARD.run("the list's window", (), || {
            if let Some(m) = MENU.get() {
                m.window_step(presenter);
            }
        });
    }
}

/// In place of the radio press: on our tab a list's (`Menu::press`; nothing
/// after a panic), and never the title's, whose visit of the focused row's
/// section would write into rows of ours (a byte at +0x50 of every row of
/// its category); the title's own elsewhere; where the shown tab cannot be
/// read, nothing.
pub(crate) extern "system" fn radio_action(presenter: usize) {
    match route_at("the radio press", presenter, true) {
        Route::Ours => GUARD.run("the radio press", (), || {
            if let Some(m) = MENU.get() {
                m.press(presenter);
            }
        }),
        Route::Nothing => {}
        Route::Theirs => {
            // SAFETY: the function as it was, with its argument.
            let original: extern "system" fn(usize) =
                unsafe { std::mem::transmute(RADIO_ACTION.load(Ordering::Acquire)) };
            original(presenter);
        }
    }
}

/// In place of RESTORE DEFAULT: a guard that keeps the title's restore from
/// ever touching a row of ours (it would restore the row's setting node,
/// which is zeroed on our rows: a fault). On our tab, its focused row to
/// `default` (nothing after a panic); the title's own elsewhere; where the
/// shown tab cannot be read, nothing. Not reached on our tab today: the
/// prompt is dim there and its key does nothing (`push_flags`).
pub(crate) extern "system" fn restore_default(presenter: usize) {
    match route_at("RESTORE DEFAULT", presenter, false) {
        Route::Ours => GUARD.run("RESTORE DEFAULT", (), || {
            if let Some(m) = MENU.get() {
                m.restore_focused(presenter);
            }
        }),
        Route::Nothing => {}
        Route::Theirs => {
            // SAFETY: the function as it was, with its argument.
            let original: extern "system" fn(usize) =
                unsafe { std::mem::transmute(RESTORE_DEFAULT.load(Ordering::Acquire)) };
            original(presenter);
        }
    }
}

/// In place of RESTORE ALL: the same guard as [`restore_default`]. On our
/// tab, every row of ours to `default`; the title's own elsewhere; where the
/// shown tab cannot be read, nothing. Its prompt is drawn dim on our tab
/// too; whether its key reaches this there was not checked in the game.
pub(crate) extern "system" fn restore_all(presenter: usize) {
    match route_at("RESTORE ALL", presenter, false) {
        Route::Ours => GUARD.run("RESTORE ALL", (), || {
            if let Some(m) = MENU.get() {
                m.restore_every();
            }
        }),
        Route::Nothing => {}
        Route::Theirs => {
            // SAFETY: the function as it was, with its argument.
            let original: extern "system" fn(usize) =
                unsafe { std::mem::transmute(RESTORE_ALL.load(Ordering::Acquire)) };
            original(presenter);
        }
    }
}

// ---------------------------------------------------------------- row slots
//
// The title calls these through the vtable copies of our row objects only:
// `row` is one of them (looked up, never trusted). Each runs under `GUARD`;
// what one returns to the title is worked out outside it, as before.

/// Slot 0 of the class and of the sub-objects: the title releases the row
/// (at every build of the tab and at the menu's close). Ours is kept for
/// the next build: nothing goes to the title's row pool.
fn release(row: usize) {
    GUARD.run("a row's release", (), || {
        let Some((r, part)) = MENU.get().and_then(|m| m.part_at(row)) else {
            return;
        };
        *Menu::part_path(r, part)
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        match part {
            Part::Own => r.listed.store(false, Ordering::Release),
            Part::Entry(n) => r.entries[n].listed.store(false, Ordering::Release),
        }
    });
}

extern "system" fn row_release(row: usize, _flag: u32) -> usize {
    release(row);
    row
}

extern "system" fn row_release_08(this: usize, _flag: u32) -> usize {
    release(this.wrapping_sub(8));
    this.wrapping_sub(8)
}

extern "system" fn row_release_10(this: usize, _flag: u32) -> usize {
    release(this.wrapping_sub(0x10));
    this.wrapping_sub(0x10)
}

extern "system" fn listener_release(listener: usize, _flag: u32) -> usize {
    let Some(m) = MENU.get() else { return listener };
    let row = listener.wrapping_sub(m.t.layout.row_listener);
    release(row);
    row
}

/// Slot 7: the row's numbers from the setting, without telling the widgets
/// (a list's rows: their radios; fallback: the numbers stay as they are).
extern "system" fn row_refresh(row: usize) {
    GUARD.run("a row's refresh", (), || {
        let Some(m) = MENU.get() else { return };
        let Some((r, part)) = m.part_at(row) else {
            return;
        };
        let Some(l) = larp_hle::settings::option(r.plan.def.key) else {
            return;
        };
        let Some((obj, _)) = m.part_obj(r, part) else {
            return;
        };
        if r.plan.widget == Widget::Dropdown {
            let on = part == Part::Entry(m.list_entry(r, &l));
            rows::write_numbers(obj, &m.t.layout, Class::Switch, rows::radio(on));
        } else {
            rows::write_numbers(obj, &m.t.layout, r.class, r.state.current(&r.plan, &l));
        }
    });
}

/// Slot 8: the row's state, as the title's rows write theirs, and whether
/// it is shown (state not 2): disabled while the option is of no use, a
/// list's entry rows hidden while it is closed. Fallback: the state byte
/// as it is, and whether that is shown (the title reads both).
extern "system" fn row_condition(row: usize) -> u8 {
    let held = || {
        MENU.get()
            .and_then(|m| peek::<u8>(row.wrapping_add(m.t.layout.row_state)))
            .map_or(1, |state| u8::from(state != 2))
    };
    GUARD
        .run("a row's condition", None, || {
            Some(MENU.get().map_or(1, |m| m.condition(row)))
        })
        .unwrap_or_else(held)
}

/// Slot 9: the row is realised with binding path `path`: kept for later
/// pushes, and the row's values pushed through it (fallback: nothing
/// pushed; the widgets show the row's fields as they are).
extern "system" fn row_notify(row: usize, path: usize) {
    GUARD.run("a row's notice", (), || {
        let Some(m) = MENU.get() else { return };
        let Some((r, part)) = m.part_at(row) else {
            return;
        };
        let Some(l) = larp_hle::settings::option(r.plan.def.key) else {
            return;
        };
        let copy = m.path_ok(path);
        let have = copy.is_some();
        *Menu::part_path(r, part)
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = copy;
        if r.plan.widget == Widget::Dropdown {
            let entry = m.list_entry(r, &l);
            if have {
                m.push_flags(r, part);
            }
            let lay = &m.t.layout;
            match part {
                Part::Own => {
                    m.push_field(
                        r,
                        part,
                        r.obj + lay.row_name,
                        m.t.dropdown.name,
                        Bits::U32(r.plan.head_key(entry)),
                    );
                    m.push_field(r, part, r.obj + lay.row_value, m.t.keys.value, Bits::U8(0));
                }
                Part::Entry(n) => {
                    let at = r.entries[n].obj;
                    m.push_field(
                        r,
                        part,
                        at + lay.row_value,
                        m.t.keys.value,
                        Bits::U8(u8::from(n == entry)),
                    );
                }
            }
            return;
        }
        let shown = r.state.current(&r.plan, &l);
        if !have {
            rows::write_numbers(m.obj(r), &m.t.layout, r.class, shown);
            return;
        }
        m.push_flags(r, Part::Own);
        m.push(r, shown);
    });
}

/// The listener's slot 1, after the title wrote the player's change into
/// the row's `Value`: the option's choice it stands for is recorded on the
/// row and shown, and the apply thread gives it to the settings. A row
/// disabled takes no change (the title does not give one: its value is
/// shown again); a list's rows change only by a press. Fallback: the
/// change is not taken.
extern "system" fn listener_changed(listener: usize, member: *const u32, _kind: u8, _at: usize) {
    GUARD.run("a row's change", (), || {
        let Some(m) = MENU.get() else { return };
        let Some((r, part)) = m.part_at(listener.wrapping_sub(m.t.layout.row_listener)) else {
            return;
        };
        if peek::<u32>(member as usize) != Some(m.t.keys.value) {
            return;
        }
        let value = rows::read_value(m.obj(r), &m.t.layout, r.class);
        m.player(r, part, value);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::tests::table;

    /// A menu over the table with stand-in vtables, at a base no game is
    /// mapped at: no title memory is read or called (no row has a binding
    /// path, so a push writes the row's byte itself).
    fn menu() -> Menu {
        Menu::with_vtables(
            table(),
            0x7F00_0000_0000,
            Kinds {
                disabled_rows: true,
                dropdowns: true,
            },
            [0x1000, 0x2000, 0x3000, 0x4000, 0x5000],
        )
    }

    fn row<'a>(m: &'a Menu, key: &str) -> &'a Row {
        m.rows.iter().find(|r| r.plan.def.key == key).unwrap()
    }

    fn listing(key: &str) -> Listing {
        let def = larp_game::settings::SETTINGS
            .iter()
            .find(|d| d.key == key)
            .unwrap();
        Listing {
            def,
            when: def.when,
            fixed_by: None,
            wanted: None,
            value: None,
            text: String::new(),
            default_text: String::new(),
            choices: def.choices.iter().map(|c| c.text.to_owned()).collect(),
            hidden: Vec::new(),
        }
    }

    /// Review finding 1: the title's condition call (slot 8) between the
    /// change of a row's use and its push must leave `Enabled` alone, so the
    /// push still finds the old byte and tells the widget.
    #[test]
    fn a_condition_between_the_change_and_its_push_keeps_the_notice() {
        let m = menu();
        let lay = m.t.layout;
        let r = row(&m, "upscaler_sharpener");
        let (obj, at) = m.part_obj(r, Part::Own).unwrap();
        r.disabled.store(true, Ordering::Release);
        m.lay_out(r, Part::Own, obj, &listing("upscaler_sharpener"));
        assert_eq!((obj.get8(lay.row_state), obj.get8(lay.row_enabled)), (1, 0));
        assert_eq!(obj.get32(m.t.disabled_rows.row_reason), r.plan.reason);
        // Its parent made it of use (another thread) ...
        r.disabled.store(false, Ordering::Release);
        // ... and the title evaluates its condition before the push.
        assert_eq!(m.condition(at), 1);
        assert_eq!(obj.get8(lay.row_state), 0);
        assert_eq!(
            obj.get8(lay.row_enabled),
            0,
            "the byte the title's push compares with is still the old one: the push tells the widget"
        );
        m.show_state(r, Part::Own);
        assert_eq!(obj.get8(lay.row_enabled), 1);
        // And back: disabled, the same way.
        r.disabled.store(true, Ordering::Release);
        assert_eq!(m.condition(at), 1);
        assert_eq!((obj.get8(lay.row_state), obj.get8(lay.row_enabled)), (1, 1));
        m.show_state(r, Part::Own);
        assert_eq!(obj.get8(lay.row_enabled), 0);
        // A list's entry rows: hidden while closed, the state byte only.
        let up = row(&m, "upscaler");
        let (entry, entry_at) = m.part_obj(up, Part::Entry(1)).unwrap();
        entry.put8(lay.row_enabled, 1);
        assert_eq!(m.condition(entry_at), 0, "hidden");
        assert_eq!(
            (entry.get8(lay.row_state), entry.get8(lay.row_enabled)),
            (2, 1)
        );
    }

    fn list_up(r: &Row) {
        r.listed.store(true, Ordering::Release);
        for e in &r.entries {
            e.listed.store(true, Ordering::Release);
        }
    }

    /// Review finding 2: a list closes when the focus leaves it downward
    /// too, or is not known; opening one closes the other.
    #[test]
    fn a_list_is_open_only_while_the_focus_is_on_it() {
        let m = menu();
        let state = m.t.layout.row_state;
        let (up, mode) = (row(&m, "upscaler"), row(&m, "upscaler_mode"));
        list_up(up);
        list_up(mode);
        let entry_states = |r: &Row| -> Vec<u8> {
            (0..r.entries.len())
                .map(|n| m.part_obj(r, Part::Entry(n)).unwrap().0.get8(state))
                .collect()
        };
        // Pressed: open, its entries shown.
        assert!(m.press_at(up.index, Part::Own));
        assert!(m.open_close(Some((up.index, Part::Own))));
        assert!(up.open.load(Ordering::Acquire));
        assert_eq!(entry_states(up), [0; 5]);
        // The focus walks its entries: stays open.
        assert!(!m.open_close(Some((up.index, Part::Entry(4)))));
        // Down past its last entry onto the next row: closed.
        assert!(m.open_close(Some((mode.index, Part::Own))));
        assert!(!up.open.load(Ordering::Acquire));
        assert_eq!(entry_states(up), [2; 5]);
        // Open again, then the next list pressed: only that one is open.
        m.press_at(up.index, Part::Own);
        m.open_close(Some((up.index, Part::Own)));
        assert!(m.press_at(mode.index, Part::Own));
        assert!(m.open_close(Some((mode.index, Part::Own))));
        assert!(!up.open.load(Ordering::Acquire) && mode.open.load(Ordering::Acquire));
        // A focus not known, or on a row of no list: closed.
        assert!(m.open_close(None));
        assert!(!mode.open.load(Ordering::Acquire));
        m.press_at(mode.index, Part::Own);
        m.open_close(Some((mode.index, Part::Own)));
        let gamma = row(&m, "gamma").index;
        assert!(m.open_close(Some((gamma, Part::Own))));
        assert!(!mode.open.load(Ordering::Acquire));
    }

    /// A disabled row takes no change: no press opens its list or picks an
    /// entry, and a value the player gave it is not asked for.
    #[test]
    fn a_disabled_row_takes_no_change() {
        let m = menu();
        let mode = row(&m, "upscaler_mode");
        list_up(mode);
        mode.disabled.store(true, Ordering::Release);
        assert!(
            !m.press_at(mode.index, Part::Own),
            "Accept on its first row"
        );
        assert!(!mode.toggle.load(Ordering::Acquire));
        assert!(
            !m.press_at(mode.index, Part::Entry(2)),
            "an entry of a closed list"
        );
        assert!(!mode.state.pending());
        // Left / Right on a disabled switch, slider or stepper.
        for key in [
            "ray_reconstruction",
            "upscaler_sharpening",
            "upscaler_sharpener",
        ] {
            let r = row(&m, key);
            r.listed.store(true, Ordering::Release);
            r.disabled.store(true, Ordering::Release);
            assert!(!m.player(r, Part::Own, 1.0), "{key}");
            assert!(!r.state.pending(), "{key}");
        }
        // Not a list: a press on it does nothing either way.
        assert!(!m.press_at(row(&m, "gamma").index, Part::Own));
    }

    /// The radio press: ours on our tab, the title's own elsewhere (and in
    /// a run without lists), nobody's where the tab cannot be read.
    #[test]
    fn the_radio_press_and_restore_go_to_their_owner() {
        assert_eq!(route(None), Route::Theirs);
        assert_eq!(route(Some(Some(false))), Route::Theirs);
        assert_eq!(route(Some(Some(true))), Route::Ours);
        assert_eq!(route(Some(None)), Route::Nothing);
    }

    /// The walk RESTORE DEFAULT's detour makes to the focused row, over
    /// sections and rows laid out as the title's (in this process's memory):
    /// sections without a shown row and hidden rows are not counted.
    #[test]
    fn the_focused_row_as_the_titles_walk_counts_it() {
        let l = &table().layout;
        // Six rows: state 0, 2 (hidden), 0 | 0, 0 | 0.
        let mut rows: Vec<Vec<u64>> = (0..6).map(|_| vec![0u64; 0x80 / 8]).collect();
        // SAFETY: inside a test buffer of ours.
        unsafe { *(rows[1].as_mut_ptr() as *mut u8).add(l.row_state) = 2 };
        let addr = |r: &Vec<u64>| r.as_ptr() as u64;
        let lists = [
            vec![addr(&rows[0]), addr(&rows[1]), addr(&rows[2])],
            vec![addr(&rows[3]), addr(&rows[4])],
            vec![addr(&rows[5])],
        ];
        // Three sections: shown, not shown, shown.
        let mut sections = vec![0u64; 3 * l.section_size / 8];
        for (i, (list, shown)) in lists.iter().zip([1u8, 0, 1]).enumerate() {
            let s = i * l.section_size / 8;
            sections[s] = u64::from(list.len() as u32) | (u64::from(list.len() as u32) << 32);
            sections[s + 1] = list.as_ptr() as u64;
            // SAFETY: inside the section of a test buffer.
            unsafe {
                *(sections.as_mut_ptr() as *mut u8).add(i * l.section_size + l.section_shown) =
                    shown
            };
        }
        let mut builder = vec![0u64; 0x240 / 8];
        // SAFETY: inside a test buffer.
        unsafe {
            let b = builder.as_mut_ptr() as *mut u8;
            *(b.add(l.builder_sections_count) as *mut u32) = 3;
            *(b.add(l.builder_sections) as *mut u64) = sections.as_ptr() as u64;
        }
        let at = builder.as_ptr() as usize;
        assert_eq!(focused_row(l, at, 0), Some(addr(&rows[0]) as usize));
        assert_eq!(
            focused_row(l, at, 1),
            Some(addr(&rows[2]) as usize),
            "the hidden one is not counted"
        );
        assert_eq!(
            focused_row(l, at, 2),
            Some(addr(&rows[5]) as usize),
            "the section without a shown row is not"
        );
        assert_eq!(focused_row(l, at, 3), None);
        // A count no list has is not read.
        // SAFETY: inside a test buffer.
        unsafe {
            *((builder.as_mut_ptr() as *mut u8).add(l.builder_sections_count) as *mut u32) = 100_000
        };
        assert_eq!(focused_row(l, at, 0), None);
    }
}
