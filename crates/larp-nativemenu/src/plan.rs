//! Which of the layer's options become rows of the tab, of which kind, in
//! which section and under which text keys (pure: the option table alone).

use larp_game::settings::{Choice, Page, SETTINGS, Setting};

use crate::text::joaat;

/// The tab's id (also its name hash) and the text key of its heading.
pub const TAB: &str = "vodka_menu";
pub const TAB_HEADING: &str = "vodka_menu_heading";

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Widget {
    /// The title's on/off switch: options whose choices are exactly off and on.
    Toggle,
    /// A slider over a run of numbers ([`scale`]): the title's slider shows
    /// its value as the raw number, so it is the choice's own number (times
    /// 100 for a percentage, with `(%)` in the label), and the meter sits
    /// where that number lies between `min` and `max`. `step` is the
    /// smallest gap between two choices; a move goes to the next choice in
    /// its direction (`rows::pick`). `whole` when every number is whole.
    Slider {
        whole: bool,
        percent: bool,
        min: f64,
        max: f64,
        step: f64,
    },
    /// Every other option: its entries are `default` and then its choices,
    /// as F10 steps through them.
    Stepper,
    /// A stepper's entries as a list ([`is_dropdown`]): a radio row of the
    /// title's with the option's label and the entry it holds, and under it
    /// a radio row per entry, shown while the list is open (the player's
    /// select on the first opens and closes it, on an entry picks that).
    Dropdown,
}

/// The fewest choices that make a stepper a list: more read faster as a
/// list than one press at a time.
pub const DROPDOWN_FROM: usize = 5;

/// The most bytes of an entry's name a stepper's value shows on one line
/// (`rows::MOST_ENTRY`): an option with a longer name is a list, whose rows
/// show a name whole.
const STEPPER_NAME: usize = 24;

/// Whether a stepper's entries are a list: [`DROPDOWN_FROM`] choices or
/// more, or a name too long for a stepper's value (the layer's `default`
/// of the upscaler: "DLSS where the card has it, else FSR").
pub fn is_dropdown(def: &Setting) -> bool {
    def.choices.len() >= DROPDOWN_FROM
        || def
            .target
            .layer_default()
            .is_some_and(|d| format!("Default ({d})").len() > STEPPER_NAME)
        || def.choices.iter().any(|c| c.text.len() > STEPPER_NAME)
}

/// When another option's number makes an option of use: its value is not
/// one of `Not`'s, or is one of `Is`'s. An option whose number is not known
/// (an option of the layer's at a `default` that names no choice, a field
/// of the title's before its first apply) needs nothing: the row is never
/// disabled for a value not known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    Not(&'static [f64]),
    Is(&'static [f64]),
}

impl Rule {
    pub fn holds(self, value: Option<f64>) -> bool {
        let Some(v) = value else { return true };
        let any = |set: &[f64]| set.iter().any(|&x| (x - v).abs() < 1e-6);
        match self {
            Rule::Not(set) => !any(set),
            Rule::Is(set) => any(set),
        }
    }
}

/// An option of use only while option `parent`'s number meets `rule`;
/// `words` says when, as a clause ("the upscaler is DLSS").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Need {
    pub parent: &'static str,
    pub rule: Rule,
    pub words: &'static str,
}

/// The options of use only while others have certain values: each read in
/// the layer's code or said by the option's own description (its source
/// beside it). The upscaler's numbers: 0 the title's own, 1 DLSS, 2 FSR,
/// 3 XeSS. Nothing is disabled where that is not established: the title's
/// render scale (`scaling_mode`, "while DLSS or FSR upscales its size is
/// used instead") is left alone, since the upscaler chosen need not be
/// the one that runs (`larp_gpu::dlss`: with neither, the title keeps its
/// own).
pub const NEEDS: &[(&str, &[Need])] = &[
    // larp_gpu::dlss: the render scale asked is the part of the output the
    // title renders at for DLSS or FSR (XeSS too: the upscaler's own text,
    // "Select DLSS, FSR or XeSS to change the render scale").
    (
        "upscaler_mode",
        &[Need {
            parent: "upscaler",
            rule: Rule::Not(&[0.0]),
            words: "the upscaler is DLSS, FSR or XeSS",
        }],
    ),
    // larp_gpu::sharpen: the strength is read by the DLSS pass of ours and
    // FSR's dispatch alone ("With the title's own upscaler nothing is
    // sharpened"; XeSS's path does not read it).
    (
        "upscaler_sharpening",
        &[Need {
            parent: "upscaler",
            rule: Rule::Not(&[0.0, 3.0]),
            words: "the upscaler is DLSS or FSR",
        }],
    ),
    // larp_gpu::sharpen: the filter is the DLSS pass's alone ("Sharpening
    // filter used with DLSS"), and it runs only at a strength above off.
    (
        "upscaler_sharpener",
        &[
            Need {
                parent: "upscaler",
                rule: Rule::Not(&[0.0, 2.0, 3.0]),
                words: "the upscaler is DLSS",
            },
            Need {
                parent: "upscaler_sharpening",
                rule: Rule::Not(&[0.0]),
                words: "the upscaler sharpening is above off",
            },
        ],
    ),
    // larp_gpu::rr: DLSS Ray Reconstruction in place of DLSS Super
    // Resolution, read at DLSS's evaluation.
    (
        "ray_reconstruction",
        &[Need {
            parent: "upscaler",
            rule: Rule::Not(&[0.0, 2.0, 3.0]),
            words: "the upscaler is DLSS",
        }],
    ),
    // larp_gpu::dlss::nr: its guides are the depth and motion vectors
    // gathered at the title's upscaler dispatch (a present without them is
    // shown as it is), and its own description: "Needs RTX 50 and DLSS, FSR
    // or XeSS upscaling." The card is not an option: nothing for it here.
    (
        "neural_rendering",
        &[Need {
            parent: "upscaler",
            rule: Rule::Not(&[0.0]),
            words: "the upscaler is DLSS, FSR or XeSS",
        }],
    ),
    // larp_gpu::dlss::nr: `present` returns at once while neural rendering
    // is not asked for; the model's size is read only past that.
    (
        "neural_rendering_scale",
        &[Need {
            parent: "neural_rendering",
            rule: Rule::Not(&[0.0]),
            words: "neural rendering is on",
        }],
    ),
    // larp_gpu::dlssfg: frame generation is offered only where the layer
    // answers the title's upscaler ("Needs DLSS, FSR or XeSS upscaling.").
    (
        "frame_generation",
        &[Need {
            parent: "upscaler",
            rule: Rule::Not(&[0.0]),
            words: "the upscaler is DLSS, FSR or XeSS",
        }],
    ),
    // larp_gpu::dlssfg: the generator generates the frames frame
    // generation asks for (none while it is off).
    (
        "frame_generator",
        &[Need {
            parent: "frame_generation",
            rule: Rule::Not(&[0.0]),
            words: "frame generation is on",
        }],
    ),
    // apps/larp first_person_fov: the base FOV is put in only while the
    // first-person view is on (`larp_hle::firstperson::on`).
    (
        "first_person_fov",
        &[Need {
            parent: "first_person",
            rule: Rule::Not(&[0.0]),
            words: "the first-person view is on",
        }],
    ),
    // Its own description: "it sets the frame rate only while the
    // frame-rate cap is 0".
    (
        "sync_interval",
        &[Need {
            parent: "frame_rate",
            rule: Rule::Is(&[0.0]),
            words: "the frame-rate cap is 0",
        }],
    ),
];

/// What option `key` needs of others (nothing for most).
pub fn needs(key: &str) -> &'static [Need] {
    NEEDS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or(&[], |(_, n)| *n)
}

/// Whether an option with `needs` is of use, by the numbers of the options
/// it names (`value_of`).
pub fn of_use(needs: &[Need], value_of: impl Fn(&str) -> Option<f64>) -> bool {
    needs.iter().all(|n| n.rule.holds(value_of(n.parent)))
}

/// A section of the tab: one per page of the F10 menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Picture,
    Untested,
}

impl Section {
    pub const ALL: [Section; 2] = [Section::Picture, Section::Untested];

    pub fn of(page: Page) -> Section {
        match page {
            Page::Picture => Section::Picture,
            Page::Untested => Section::Untested,
        }
    }

    /// Its heading's text key and the heading.
    pub fn key(self) -> u32 {
        joaat(match self {
            Section::Picture => "vodka_menu_picture",
            Section::Untested => "vodka_menu_untested",
        })
    }

    pub fn heading(self) -> &'static str {
        match self {
            Section::Picture => "Picture",
            Section::Untested => "Untested",
        }
    }

    /// The title sorts sections by priority, high first, and not stably.
    pub fn priority(self) -> u32 {
        match self {
            Section::Picture => 2,
            Section::Untested => 1,
        }
    }
}

/// One row: the option, its kind, its section and its keys.
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub def: &'static Setting,
    pub widget: Widget,
    pub section: Section,
    /// Its place in its section: distinct, high first (the title's sort is
    /// not stable); a list's entry rows take the [`PRIORITY_STEP`] - 1
    /// below it.
    pub priority: u32,
    pub label: u32,
    pub about: u32,
    /// A stepper's entries' text keys are `values + n` (`n` 0 for
    /// `default`, then the choices), when its entries are shown by name; a
    /// list's entry rows are labelled by those, its first row by
    /// `values + LIST_HEAD + n` (the label and the entry it holds).
    pub values: u32,
    /// What the option needs of others ([`NEEDS`]), the text key of why
    /// its row is disabled while it is of no use, and whether its label is
    /// set in under its parent (the rows above it up to the parent all
    /// need that parent).
    pub needs: &'static [Need],
    pub reason: u32,
    pub child: bool,
}

impl Row {
    /// The stepper's entries: `default` and the choices.
    pub fn entries(&self) -> usize {
        self.def.choices.len() + 1
    }

    /// A list's first row's label key for entry `n`.
    pub fn head_key(&self, n: usize) -> u32 {
        self.values + LIST_HEAD + n as u32
    }
}

/// The gap between two options' priorities: room for a list's entry rows.
pub const PRIORITY_STEP: u32 = 64;

/// A list's first row's label keys follow its entries': the most entries
/// a list has.
pub const LIST_HEAD: u32 = 32;

/// Why an option is not a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOut {
    /// Given at the launch alone (the output size).
    AtLaunch,
    /// Kept in the file only, as in F10.
    IniOnly,
}

/// Every option, as a row or left out, in the table's order.
pub struct Plan {
    pub rows: Vec<Row>,
    pub left_out: Vec<(&'static Setting, LeftOut)>,
}

fn is_switch(choices: &[Choice]) -> bool {
    matches!(choices, [off, on] if off.text == "off" && off.value == 0.0 && on.text == "on" && on.value == 1.0)
}

/// The fewest choices a slider is made for: fewer read as well one by one.
pub const SLIDER_FROM: usize = 4;

/// The number a choice's text says, in the unit the text uses: its number
/// (`off` for 0), or a percentage (`20%` for 0.2) as `(20, true)`; `None`
/// when the text is a word or does not say the choice's own number.
fn number_of(c: &Choice) -> Option<(f64, bool)> {
    if c.text == "off" && c.value == 0.0 {
        return Some((0.0, false));
    }
    if let Some(pct) = c.text.strip_suffix('%') {
        let n = pct.parse::<f64>().ok()?;
        return ((n / 100.0 - c.value).abs() < 1e-9).then_some((n, true));
    }
    let n = c.text.parse::<f64>().ok()?;
    ((n - c.value).abs() < 1e-9).then_some((n, false))
}

/// The choices as a scale, when they are one: [`SLIDER_FROM`] choices or
/// more, each text the choice's own number (all percentages or none), in
/// strictly rising order, none below zero. Evenly spaced or not: the slider
/// shows each choice's real number where it lies. The numbers as shown, and
/// whether they are percentages.
///
/// None below zero: the title's slider draws its meter wrong for a range
/// that starts below zero (live check P-1, 2026-12-12: Vehicle detail bias
/// -1..1 and Texture level bias -2..1 at 0 drew the handle at the left end
/// and an empty bar; the number was right). How its meter fills was not
/// found in the title (the prefab binds the meter's `Minimum`, `Maximum`
/// and `Value` to the row's; the meter's own code was not read), so such
/// an option stays a stepper by name.
pub fn scale(choices: &[Choice]) -> Option<(Vec<f64>, bool)> {
    if choices.len() < SLIDER_FROM {
        return None;
    }
    let numbers: Vec<(f64, bool)> = choices.iter().map(number_of).collect::<Option<_>>()?;
    let percent = numbers.iter().any(|n| n.1);
    // `off` (0) counts as a percentage of 0 among percentages.
    if numbers.iter().any(|n| n.1 != percent && n.0 != 0.0) {
        return None;
    }
    let shown: Vec<f64> = numbers.iter().map(|n| n.0).collect();
    (shown[0] >= 0.0 && shown.windows(2).all(|w| w[1] > w[0])).then_some((shown, percent))
}

/// The kind of row an option gets.
pub fn widget(def: &Setting) -> Widget {
    if is_switch(def.choices) {
        return Widget::Toggle;
    }
    match scale(def.choices) {
        Some((shown, percent)) => Widget::Slider {
            whole: shown.iter().all(|v| v.fract() == 0.0),
            percent,
            min: shown[0],
            max: shown[shown.len() - 1],
            step: shown
                .windows(2)
                .map(|w| w[1] - w[0])
                .fold(f64::INFINITY, f64::min),
        },
        None => Widget::Stepper,
    }
}

/// The text keys of an option's row.
pub fn label_key(def: &Setting) -> u32 {
    joaat(&format!("vodka_menu_{}", def.key))
}

pub fn about_key(def: &Setting) -> u32 {
    joaat(&format!("vodka_menu_{}_about", def.key))
}

/// The first of a stepper's 64 entry keys: within 0x4000_0000..0x8000_0000,
/// so the row's value (an i32) holds it.
pub fn values_key(def: &Setting) -> u32 {
    (joaat(&format!("vodka_menu_{}_values", def.key)) & 0x3FFF_FFC0) | 0x4000_0000
}

pub fn reason_key(def: &Setting) -> u32 {
    joaat(&format!("vodka_menu_{}_reason", def.key))
}

/// The plan of the whole table, every kind of row there.
pub fn plan() -> Plan {
    plan_with(true)
}

/// The plan of the whole table; with `dropdowns` false a list is a
/// stepper (what the dropdowns rest on is not in the image).
pub fn plan_with(dropdowns: bool) -> Plan {
    let mut rows: Vec<Row> = Vec::new();
    let mut left_out = Vec::new();
    for def in SETTINGS {
        let why = if def.at_launch() {
            Some(LeftOut::AtLaunch)
        } else if def.ini_only() {
            Some(LeftOut::IniOnly)
        } else {
            None
        };
        match why {
            Some(why) => left_out.push((def, why)),
            None => {
                let needs = needs(def.key);
                let section = Section::of(def.page);
                rows.push(Row {
                    def,
                    widget: match widget(def) {
                        Widget::Stepper if dropdowns && is_dropdown(def) => Widget::Dropdown,
                        w => w,
                    },
                    section,
                    priority: 0,
                    label: label_key(def),
                    about: about_key(def),
                    values: values_key(def),
                    needs,
                    reason: reason_key(def),
                    child: !needs.is_empty() && set_in(&rows, section, needs),
                });
            }
        }
    }
    for section in Section::ALL {
        let n = rows.iter().filter(|r| r.section == section).count() as u32;
        for (k, r) in rows.iter_mut().filter(|r| r.section == section).enumerate() {
            r.priority = (n - k as u32) * PRIORITY_STEP;
        }
    }
    Plan { rows, left_out }
}

/// Whether a row needing `needs` follows its parents: each parent is in
/// the run of rows right above it (in its section) that ends at the first
/// row needing nothing.
fn set_in(above: &[Row], section: Section, needs: &[Need]) -> bool {
    let mut run = Vec::new();
    for r in above.iter().rev() {
        if r.section != section {
            break;
        }
        run.push(r.def.key);
        if !r.child {
            break;
        }
    }
    needs.iter().all(|n| run.contains(&n.parent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_game::settings::When;

    fn count(plan: &Plan, f: impl Fn(&Row) -> bool) -> usize {
        plan.rows.iter().filter(|r| f(r)).count()
    }

    #[test]
    fn every_option_is_a_row_or_left_out_for_a_reason() {
        let plan = plan();
        assert_eq!(SETTINGS.len(), 115);
        assert_eq!(plan.rows.len() + plan.left_out.len(), SETTINGS.len());
        assert_eq!(plan.rows.len(), 113);
        let left: Vec<(&str, LeftOut)> = plan.left_out.iter().map(|(d, w)| (d.key, *w)).collect();
        assert_eq!(
            left,
            [
                ("resolution", LeftOut::AtLaunch),
                ("frame_warp", LeftOut::IniOnly),
            ]
        );
        assert_eq!(count(&plan, |r| r.section == Section::Picture), 32);
        // The options that take effect at the next start are rows, as in F10.
        for key in [
            "hdr",
            "depth_of_field",
            "vignette",
            "aim_vignette",
            "dark_edges",
            "heat_haze",
        ] {
            let r = plan.rows.iter().find(|r| r.def.key == key).expect(key);
            assert!(
                matches!(r.def.when, When::Start(_)) && r.widget == Widget::Toggle,
                "{key}"
            );
        }
        // Since 0.7.0 reflection quality waits for the next start too.
        let r = plan
            .rows
            .iter()
            .find(|r| r.def.key == "reflection_quality")
            .unwrap();
        assert!(matches!(r.def.when, When::Start(_)) && r.widget == Widget::Stepper);
        assert_eq!(count(&plan, |r| r.section == Section::Untested), 81);
        // The texts a build of the menu makes: the heading, two sections, a
        // label and a description per row, a name per stepper entry, two
        // per list entry (its row, and the list's first row naming it), why
        // per option that needs another.
        let entries = |w: Widget| -> usize {
            plan.rows
                .iter()
                .filter(|r| r.widget == w)
                .map(Row::entries)
                .sum()
        };
        let needing = plan.rows.iter().filter(|r| !r.needs.is_empty()).count();
        assert_eq!(
            (entries(Widget::Stepper), entries(Widget::Dropdown), needing),
            (221, 41, 10)
        );
        assert_eq!(
            3 + 2 * plan.rows.len()
                + entries(Widget::Stepper)
                + 2 * entries(Widget::Dropdown)
                + needing,
            542
        );
    }

    #[test]
    fn the_kinds_of_row() {
        let plan = plan();
        let toggles: Vec<&str> = plan
            .rows
            .iter()
            .filter(|r| r.widget == Widget::Toggle)
            .map(|r| r.def.key)
            .collect();
        assert_eq!(toggles.len(), 23);
        for key in [
            "ray_reconstruction",
            // 0.7.2's.
            "neural_rendering",
            "first_person",
            "motion_blur",
            "async_compute_enabled",
            "vrs_enabled",
            "map_msaa",
        ] {
            assert!(toggles.contains(&key), "{key}");
        }
        // Sliders by the rule: four choices or more, each its own number (or
        // percentage), rising; evenly spaced or not.
        let sliders: Vec<&str> = plan
            .rows
            .iter()
            .filter(|r| matches!(r.widget, Widget::Slider { .. }))
            .map(|r| r.def.key)
            .collect();
        for key in [
            "frame_rate",
            "upscaler_sharpening",
            "draw_scale",
            "crowd_density",
            "traffic_density",
            "motion_blur_limit",
            "motion_blur_scale",
            "gamma",
            "sync_interval",
            "lod_scale",
            "tex_lod_scale_slod4",
            "water_reflection_res_x",
            // 0.7.0's: whole degrees 70..120, and 75%..200%.
            "first_person_fov",
            "panel_scale",
        ] {
            assert!(sliders.contains(&key), "{key}");
        }
        assert_eq!(sliders.len(), 38, "{sliders:?}");
        let widget = |key: &str| plan.rows.iter().find(|r| r.def.key == key).unwrap().widget;
        assert_eq!(
            widget("draw_scale"),
            Widget::Slider {
                whole: true,
                percent: true,
                min: 20.0,
                max: 150.0,
                step: 10.0
            }
        );
        assert_eq!(
            widget("gamma"),
            Widget::Slider {
                whole: true,
                percent: false,
                min: 0.0,
                max: 30.0,
                step: 1.0
            }
        );
        let Widget::Slider {
            whole,
            percent,
            min,
            max,
            step,
        } = widget("upscaler_sharpening")
        else {
            panic!()
        };
        assert!(!whole && !percent && (min, max) == (0.0, 1.0) && (step - 0.1).abs() < 1e-9);
        assert_eq!(
            widget("motion_blur_scale"),
            Widget::Slider {
                whole: false,
                percent: false,
                min: 0.25,
                max: 2.0,
                step: 0.25
            }
        );
        assert_eq!(
            widget("first_person_fov"),
            Widget::Slider {
                whole: true,
                percent: false,
                min: 70.0,
                max: 120.0,
                step: 1.0
            }
        );
        assert_eq!(
            widget("panel_scale"),
            Widget::Slider {
                whole: true,
                percent: true,
                min: 75.0,
                max: 200.0,
                step: 25.0
            }
        );
        // Lists: five choices or more, or a name too long for a stepper.
        let lists: Vec<&str> = plan
            .rows
            .iter()
            .filter(|r| r.widget == Widget::Dropdown)
            .map(|r| r.def.key)
            .collect();
        assert_eq!(
            lists,
            [
                "upscaler",
                "upscaler_mode",
                "frame_generator",
                "scaling_mode",
                "vehicle_lod_bias",
                "manual_mip_bias"
            ]
        );
        assert!(
            plan.rows
                .iter()
                .all(|r| r.entries() as u32 <= LIST_HEAD || r.widget != Widget::Dropdown)
        );
        assert_eq!(
            count(&plan, |r| r.widget == Widget::Stepper),
            113 - 23 - 38 - 6
        );
        // Without what the lists rest on, every one is a stepper again.
        let steppers = plan_with(false)
            .rows
            .iter()
            .filter(|r| r.widget == Widget::Stepper)
            .count();
        assert_eq!(steppers, 52);
        // Not switches although two-valued: their words are not off and on.
        assert_eq!(widget("display_mode"), Widget::Stepper);
        // Words, fractions as text, or fewer than four: steppers (the long
        // ones lists, above).
        for key in ["water_quality", "taa", "desired_fps", "reflex"] {
            assert_eq!(widget(key), Widget::Stepper, "{key}");
        }
        for key in [
            "upscaler_mode",
            "scaling_mode",
            // A scale below zero (the title's meter draws it wrong).
            "vehicle_lod_bias",
            "manual_mip_bias",
        ] {
            assert_eq!(widget(key), Widget::Dropdown, "{key}");
        }
    }

    #[test]
    fn the_scale_rule() {
        use larp_game::settings::Choice;
        let c = |text: &'static str, value: f64| Choice { text, value };
        assert_eq!(
            scale(&[c("off", 0.0), c("25%", 0.25), c("50%", 0.5), c("100%", 1.0)]),
            Some((vec![0.0, 25.0, 50.0, 100.0], true))
        );
        // Three are too few; a word, a text not its own number, a fall, a mix: none.
        assert_eq!(scale(&[c("1", 1.0), c("2", 2.0), c("3", 3.0)]), None);
        assert_eq!(
            scale(&[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("max", 4.0)]),
            None
        );
        assert_eq!(
            scale(&[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("5", 4.0)]),
            None
        );
        assert_eq!(
            scale(&[c("1", 1.0), c("3", 3.0), c("2", 2.0), c("4", 4.0)]),
            None
        );
        assert_eq!(
            scale(&[c("1", 1.0), c("2", 2.0), c("300%", 3.0), c("4", 4.0)]),
            None
        );
        assert_eq!(
            scale(&[c("1", 1.0), c("2", 2.0), c("4", 4.0), c("8", 8.0)]),
            Some((vec![1.0, 2.0, 4.0, 8.0], false))
        );
        // Below zero: none (the title's meter draws such a range wrong).
        assert_eq!(
            scale(&[c("-1", -1.0), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)]),
            None
        );
        assert_eq!(
            scale(&[c("0", 0.0), c("0.5", 0.5), c("1", 1.0), c("2", 2.0)]),
            Some((vec![0.0, 0.5, 1.0, 2.0], false))
        );
    }

    #[test]
    fn keys_and_priorities_are_distinct() {
        let plan = plan();
        let mut keys = vec![
            joaat(TAB),
            joaat(TAB_HEADING),
            Section::Picture.key(),
            Section::Untested.key(),
        ];
        for r in &plan.rows {
            keys.push(r.label);
            keys.push(r.about);
            if !r.needs.is_empty() {
                keys.push(r.reason);
            }
            if matches!(r.widget, Widget::Stepper | Widget::Dropdown) {
                assert!(r.entries() <= 64, "{}", r.def.key);
                assert!(r.values >= 0x4000_0000 && r.values < 0x8000_0000 - 64);
                keys.extend((0..r.entries() as u32).map(|n| r.values + n));
            }
            if r.widget == Widget::Dropdown {
                assert!(r.entries() as u32 <= LIST_HEAD);
                keys.extend((0..r.entries()).map(|n| r.head_key(n)));
            }
        }
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n, "a text key is used twice");
        for section in Section::ALL {
            let mut p: Vec<u32> = plan
                .rows
                .iter()
                .filter(|r| r.section == section)
                .map(|r| r.priority)
                .collect();
            let len = p.len() as u32;
            assert!(
                p.windows(2).all(|w| w[0] > w[1]),
                "high first in the table's order"
            );
            p.sort_unstable();
            assert_eq!(p, (1..=len).map(|k| k * PRIORITY_STEP).collect::<Vec<_>>());
        }
        // A list's entry rows fit between it and the next row.
        for r in plan.rows.iter().filter(|r| r.widget == Widget::Dropdown) {
            assert!((r.entries() as u32) < PRIORITY_STEP);
        }
    }

    /// The options that need others: each names options of the table that
    /// are rows above it, its label is set in where its parents are the
    /// rows right above it, and a value not known needs nothing.
    #[test]
    fn options_that_need_others() {
        let plan = plan();
        let at = |key: &str| plan.rows.iter().position(|r| r.def.key == key).unwrap();
        let needing: Vec<(&str, bool)> = plan
            .rows
            .iter()
            .filter(|r| !r.needs.is_empty())
            .map(|r| (r.def.key, r.child))
            .collect();
        assert_eq!(
            needing,
            [
                ("upscaler_mode", true),
                ("upscaler_sharpening", true),
                ("upscaler_sharpener", true),
                ("ray_reconstruction", true),
                ("neural_rendering", true),
                ("neural_rendering_scale", true),
                ("frame_generation", true),
                ("frame_generator", true),
                ("first_person_fov", true),
                // Far below the frame-rate cap: not set in.
                ("sync_interval", false),
            ]
        );
        for (key, needs) in NEEDS {
            let child = at(key);
            for n in *needs {
                assert!(at(n.parent) < child, "{key} after {}", n.parent);
                assert_eq!(plan.rows[at(n.parent)].section, plan.rows[child].section);
                assert!(!n.words.is_empty() && !n.words.ends_with('.'));
            }
        }
        // The upscaler's numbers: 0 the title's own, 1 DLSS, 2 FSR, 3 XeSS.
        let upscaler = larp_game::settings::SETTINGS
            .iter()
            .find(|d| d.key == "upscaler")
            .unwrap();
        let number = |text: &str| {
            upscaler
                .choices
                .iter()
                .find(|c| c.text == text)
                .unwrap()
                .value
        };
        assert_eq!(
            [number("off"), number("dlss"), number("fsr"), number("xess")],
            [0.0, 1.0, 2.0, 3.0]
        );
        let of = |key: &str, values: &[(&str, Option<f64>)]| {
            of_use(needs(key), |k| {
                values.iter().find(|v| v.0 == k).and_then(|v| v.1)
            })
        };
        assert!(!of("upscaler_mode", &[("upscaler", Some(0.0))]));
        assert!(of("upscaler_mode", &[("upscaler", Some(3.0))]));
        // `default` of the upscaler names no choice: not known, needs nothing.
        assert!(of("upscaler_mode", &[("upscaler", None)]));
        assert!(!of("upscaler_sharpening", &[("upscaler", Some(3.0))]));
        assert!(of("upscaler_sharpening", &[("upscaler", Some(2.0))]));
        assert!(of(
            "upscaler_sharpener",
            &[("upscaler", Some(1.0)), ("upscaler_sharpening", Some(0.2))]
        ));
        assert!(!of(
            "upscaler_sharpener",
            &[("upscaler", Some(1.0)), ("upscaler_sharpening", Some(0.0))]
        ));
        assert!(!of(
            "upscaler_sharpener",
            &[("upscaler", Some(2.0)), ("upscaler_sharpening", Some(0.5))]
        ));
        assert!(!of("ray_reconstruction", &[("upscaler", Some(2.0))]));
        assert!(!of("neural_rendering", &[("upscaler", Some(0.0))]));
        assert!(of("neural_rendering", &[("upscaler", Some(3.0))]));
        assert!(!of(
            "neural_rendering_scale",
            &[("neural_rendering", Some(0.0))]
        ));
        assert!(of(
            "neural_rendering_scale",
            &[("neural_rendering", Some(1.0))]
        ));
        assert!(!of("frame_generator", &[("frame_generation", Some(0.0))]));
        assert!(of("frame_generator", &[("frame_generation", Some(2.0))]));
        assert!(!of("first_person_fov", &[("first_person", Some(0.0))]));
        assert!(of("sync_interval", &[("frame_rate", Some(0.0))]));
        assert!(!of("sync_interval", &[("frame_rate", Some(30.0))]));
        assert!(of("sync_interval", &[]), "the title's value not known yet");
        assert!(of("gamma", &[]), "most options need nothing");
    }
}
