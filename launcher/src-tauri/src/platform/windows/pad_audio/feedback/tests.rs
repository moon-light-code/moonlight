use super::*;

fn controller(edge: bool, id: u128) -> (Option<GUID>, PadAudio) {
    (
        Some(GUID::from_u128(id)),
        PadAudio::new(edge, State::Active),
    )
}

#[test]
fn session_is_scoped_to_one_physical_controller() {
    let control = Arc::new(Control::default());
    let mut pads = [controller(false, 1)];
    control.identify(&mut pads);
    let id = pads[0].1.session.unwrap();
    let mut other = [controller(true, 2)];
    let test = control.reserve(10, id).unwrap();
    assert!(control.reserve(11, id).is_err());
    control.identify(&mut pads);
    assert_eq!(pads[0].1.session, Some(id));
    assert!(!test.cancelled());
    control.identify(&mut other);
    assert!(test.cancelled());
    drop(test);
    assert!(control.reserve(11, id).is_err());
    assert_ne!(other[0].1.session, Some(id));
    control.identify(&mut [controller(true, 3)]);
    assert!(control.reserve(11, other[0].1.session.unwrap()).is_err());
    let mut multiple = [controller(false, 1), controller(true, 2)];
    control.identify(&mut multiple);
    assert!(multiple.iter().all(|(_, pad)| pad.session.is_none()));
    multiple[1].1.state = State::Bluetooth;
    control.identify(&mut multiple);
    let again = multiple[0].1.session.unwrap();
    assert_ne!(again, id);
    assert_eq!(multiple[1].1.session, None);
    assert!(
        !serde_json::to_string(&multiple[0].1)
            .unwrap()
            .contains("owner")
    );
    control.identify(&mut []);
    assert!(control.reserve(12, again).is_err());
}

#[test]
fn stop_can_beat_reservation_and_a_late_stop_cannot_cancel_the_next_request() {
    let control = Arc::new(Control::default());
    let mut pads = [controller(false, 1)];
    control.identify(&mut pads);
    let id = pads[0].1.session.unwrap();
    control.stop(Some(21));
    assert!(control.reserve(21, id).is_err());
    let t = control.reserve(22, id).unwrap();
    control.stop(Some(21));
    assert!(!t.cancelled());
    control.stop(None);
    assert!(t.cancelled());
    drop(t);
    control.shutdown();
    assert!(control.reserve(30, id).is_err());
}

#[test]
fn trigger_requires_a_fresh_squeeze_hold_vibration_and_release() {
    let mut s = Trigger::default();
    let mut at = |ms, v| s.advance(Duration::from_millis(ms), v).unwrap();
    assert_eq!(at(0, 251).phase, "rest");
    assert_eq!(at(40, 0).drive, Some(Drive::Active));
    assert_eq!(at(60, 54).phase, "press");
    assert_eq!(at(90, 111).phase, "hold");
    assert_eq!(at(240, 0).phase, "press");
    assert_eq!(at(500, 97).phase, "hold");
    assert_eq!(at(899, 92).drive, None);
    assert_eq!(at(900, 116).drive, Some(Drive::Vibrate));
    assert_eq!(at(901, 120).drive, None);
    assert_eq!(at(1550, 152).drive, Some(Drive::Off));
    assert!(!at(2000, 66).complete);
    assert!(at(2500, 0).complete);
}

#[test]
fn no_press_too_short_or_still_held_never_counts_as_a_completed_trigger() {
    let mut s = Trigger::default();
    s.advance(Duration::ZERO, 0).unwrap();
    assert_eq!(
        s.advance(Duration::from_secs(12), 0)
            .unwrap_err()
            .to_string(),
        "press"
    );
    let mut s = Trigger::Pulse(Duration::ZERO);
    assert_eq!(
        s.advance(Duration::from_millis(100), 0)
            .unwrap_err()
            .to_string(),
        "early"
    );
    let mut s = Trigger::Release;
    assert_eq!(
        s.advance(Duration::from_secs(12), 120)
            .unwrap_err()
            .to_string(),
        "release"
    );
}

#[test]
fn usb_input_and_feedback_are_confined_to_the_requested_side() {
    let mut buf = [0u8; 64];
    buf[0] = 1;
    buf[5] = 131;
    buf[6] = 197;
    assert_eq!(signals::travel(Kind::L2, &buf).unwrap(), 131);
    assert_eq!(signals::travel(Kind::R2, &buf).unwrap(), 197);
    assert!(signals::travel(Kind::Speaker, &buf).is_err());
    assert!(signals::travel(Kind::L2, &buf[..6]).is_err());
    buf[0] = 0x31;
    assert!(signals::travel(Kind::L2, &buf).is_err());
    for (side, flag, offset, idle) in [(Kind::L2, 8, 22, 11), (Kind::R2, 4, 11, 22)] {
        for (drive, mode, freq) in [
            (Drive::Active, 0x21, 0),
            (Drive::Vibrate, 0x26, 24),
            (Drive::Off, 5, 0),
        ] {
            let r = report(side, drive);
            assert_eq!(
                [r[0], r[1], r[offset], r[offset + 9]],
                [2, flag, mode, freq]
            );
            assert_eq!(&r[idle..idle + 11], &[0; 11]);
            assert_eq!(&r[33..], &[0; 15]);
            if drive != Drive::Off {
                assert_eq!(&r[offset + 1..offset + 3], &[0xfc, 0x03]);
            }
        }
    }
}

#[test]
fn two_short_balanced_taps_only_reach_the_selected_grip() {
    for (side, channel) in [(Kind::Left, 2), (Kind::Right, 3)] {
        let mut sum = 0f64;
        let mut active = 0;
        for i in 0..38_400 {
            let mut frame = sample(side, signals::Peaks::new(Level::Original), i);
            let v = frame[channel];
            assert!(v.abs() <= 0.321);
            if v != 0.0 {
                assert!((10560..10944).contains(&i) || (24000..24384).contains(&i));
                assert!(illuminated(side, i));
                sum += v as f64;
                active += 1;
            }
            frame[channel] = 0.0;
            assert_eq!(frame, [0.0; 4]);
        }
        assert_eq!(active, 768);
        assert!(sum.abs() < 0.0001);
        assert_eq!(&report(side, Drive::Active)[1..], &[0; 47]);
    }
}

#[test]
fn speaker_is_a_single_bounded_beep_with_explicit_route_reset() {
    let mut active = 0;
    for i in 0..38_400 {
        let [l, r, a, b] = sample(Kind::Speaker, signals::Peaks::new(Level::Original), i);
        assert_eq!([a, b], [0.0; 2]);
        assert_eq!(l, r);
        assert!(l.abs() <= 0.073);
        active += usize::from(l != 0.0);
    }
    assert!(active > 8400 && active <= 8640);
    assert_eq!(report(Kind::Speaker, Drive::Active)[8], 0x30);
    assert_eq!(report(Kind::Speaker, Drive::Off)[8], 0);
}

#[test]
#[ignore = "requires one USB DualSense; sends short grip and speaker checks, then cancels each trigger"]
fn live_guided_usb() {
    let control = Arc::new(Control::default());
    let pads = super::super::inspect(&control).unwrap();
    let session = pads.iter().find_map(|p| p.session).unwrap();
    for (i, kind) in [Kind::Left, Kind::Right, Kind::Speaker, Kind::L2, Kind::R2]
        .into_iter()
        .enumerate()
    {
        let request = 50 + i as u32;
        let test = control.reserve(request, session).unwrap();
        let trigger = matches!(kind, Kind::L2 | Kind::R2);
        let seen = std::cell::Cell::new(0);
        let complete = test
            .run(kind, Level::Max, |progress| {
                println!("{kind:?} {} {}", progress.phase, progress.travel);
                if trigger {
                    seen.set(seen.get() + 1);
                    if progress.phase == "press" {
                        std::thread::sleep(Duration::from_millis(160));
                        control.stop(Some(request));
                    }
                } else if progress.phase == "signal" {
                    seen.set(seen.get() + 1);
                }
            })
            .unwrap();
        assert_eq!(complete, !trigger);
        if trigger {
            assert!(seen.get() >= 1);
        } else {
            assert_eq!(seen.get(), if kind == Kind::Speaker { 1 } else { 2 });
        }
        println!("{kind:?} output reset");
    }
}

#[test]
fn guide_levels_raise_only_the_requested_output_and_keep_the_taps_separate() {
    for (level, grip, sound) in [
        (Level::Gentle, 0.20191, 0.03609),
        (Level::Original, 0.25419, 0.072),
        (Level::Boost, 0.50717, 0.10170),
        (Level::Strong, 0.63848, 0.12804),
        (Level::Max, 0.96, 0.20292),
    ] {
        for (kind, channel) in [(Kind::Left, 2), (Kind::Right, 3), (Kind::Speaker, 0)] {
            let mut peak = 0f32;
            let mut active = 0;
            let mut sum = 0f64;
            for i in 0..38_400 {
                let mut samples = sample(kind, signals::Peaks::new(level), i);
                let value = samples[channel];
                peak = peak.max(value.abs());
                sum += f64::from(value);
                active += usize::from(value != 0.0);
                if level == Level::Max && kind != Kind::Speaker {
                    assert_eq!(
                        value != 0.0,
                        (10560..11136).contains(&i) || (24000..24576).contains(&i)
                    );
                } else {
                    assert_eq!(
                        value == 0.0,
                        sample(kind, signals::Peaks::new(Level::Original), i)[channel] == 0.0
                    );
                }
                samples[channel] = 0.0;
                if kind == Kind::Speaker {
                    assert_eq!(samples[1], value);
                    samples[1] = 0.0;
                }
                assert_eq!(samples, [0.0; 4]);
            }
            if kind != Kind::Speaker {
                assert_eq!(active, if level == Level::Max { 1152 } else { 768 });
                assert!(sum.abs() < 0.0001);
            }
            let expected = if kind == Kind::Speaker { sound } else { grip };
            assert!((peak - expected).abs() < 0.0001);
        }
    }
}
