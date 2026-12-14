//! Exercise the real XApu command ABI with generated Opus and WAV data,
//! including both VODKA codecs and the background decoder queue.
use super::*;
use crate::modules::apu::{
    self, ACTIVATE, Activate, ApuResult, BAD_PACKET, CommandId, ConnectInput, Connection,
    DEACTIVATE, DECODE_OPUS, DEINTERLEAVED_OUTPUT, Decoder, E_INVALIDARG, PROCESS, Process, RESET,
    RESULT_EVENT, S_OK, SIGNAL, XApuConnect, XApuDisconnect, XApuEnqueueCommand,
    XApuGetResultCount,
};
use opus_pure::{Application, OpusDecoder, OpusEncoder};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const FRAMES: usize = 960;

fn id(kind: u32, stream: u32) -> CommandId {
    CommandId {
        kind,
        stream,
        sequence: 7,
        options: 0,
        context: 0x1234,
    }
}

fn activate(stream: u32, channels: u32) -> Activate {
    Activate {
        id: id(ACTIVATE, stream),
        channels,
        init_length: 0,
        init: std::ptr::null(),
        start_pitch: 1.,
        processing_length: 0,
        processing: std::ptr::null_mut(),
    }
}

fn run(handle: *mut Connection, command: *const CommandId) -> ApuResult {
    assert_eq!(
        XApuEnqueueCommand(handle, command, std::ptr::null_mut()),
        S_OK
    );
    let mut result = std::mem::MaybeUninit::uninit();
    assert_eq!(apu::XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
    // SAFETY: a successful dequeue initialized the full result.
    unsafe { result.assume_init() }
}

fn packets() -> [Vec<u8>; 3] {
    let mut enc = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
    [300., 400., 600.].map(|freq| {
        let tone: Vec<f32> = (0..FRAMES)
            .map(|i| (i as f32 * freq * std::f32::consts::TAU / 48_000.).sin() * 0.1)
            .collect();
        let mut bytes = vec![0; 1500];
        let size = enc.encode(&tone, FRAMES, &mut bytes).unwrap();
        assert!(size >= 16 && bytes[0] & 4 == 0);
        bytes.truncate(size);
        bytes
    })
}

fn take(id: u8, first: &[u8], second: &[u8], value: i16) -> Line {
    Line {
        clip: None,
        scene: false,
        stats: Stats::default(),
        id: [id; 24],
        packets: [first, second]
            .map(|bytes| Packet {
                hash: *blake3::hash(bytes).as_bytes(),
                frames: FRAMES,
            })
            .into(),
        skip: 32,
        end: 2 * FRAMES,
        samples: Some(vec![value; 2 * FRAMES - 32].into()),
    }
}

struct Audio {
    handle: *mut Connection,
    base: *mut u8,
}

impl Drop for Audio {
    fn drop(&mut self) {
        assert_eq!(XApuDisconnect(self.handle), S_OK);
    }
}

impl Audio {
    /// Seed the real pool with the requested backend. No process-wide
    /// environment changes or shared catalogue state between tests.
    fn new(bridge: Option<Arc<Bridge>>, pure: bool, channels: usize, background: bool) -> Self {
        let input = ConnectInput {
            process: DECODE_OPUS,
            streams: 2,
            commands_per_stream: 4,
            memory: 0x4_0000,
            frames_per_output: 0,
            options: DEINTERLEAVED_OUTPUT | RESULT_EVENT,
        };
        let mut output = std::mem::MaybeUninit::uninit();
        let mut handle = std::ptr::null_mut();
        assert_eq!(XApuConnect(&input, output.as_mut_ptr(), &mut handle), S_OK);
        // SAFETY: the live connection returned a valid allocation on success.
        let base = unsafe { output.assume_init() }.memory.cast::<u8>();
        // SAFETY: this test is the sole owner and no commands have been sent.
        let connection = unsafe { &mut *handle };
        connection.asynchronous = background;
        let shared = Arc::get_mut(&mut connection.shared).unwrap();
        shared.voice = bridge;
        for _ in 0..2 {
            let decoder = if pure {
                Decoder::Pure(OpusDecoder::new(48_000, channels).unwrap())
            } else {
                Decoder::Lib(larp_opus::Decoder::new(48_000, channels).unwrap())
            };
            shared.spare.get_mut().unwrap().push(decoder);
        }
        Self { handle, base }
    }

    fn activate(&self, stream: u32, channels: u32) {
        let start = activate(stream, channels);
        let result = run(self.handle, (&raw const start).cast());
        assert_eq!({ result.error }, S_OK);
    }

    fn packet(&self, lane: usize, stream: u32, bytes: &[u8], count: u32) -> Process {
        assert!(lane < 4 && bytes.len() < 2048);
        let input = self.base.wrapping_add(lane * 2048);
        // SAFETY: every in-flight packet gets a separate 2 KiB input slot
        // and a misaligned 8 KiB output slot in this 256 KiB connection.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), input, bytes.len()) };
        Process {
            id: id(PROCESS, stream),
            pitch_ramp: 0.,
            target_pitch: 1.,
            first_frame: 120,
            frame_count: count,
            input_length: bytes.len() as u32,
            input,
            output_length: 8192,
            output: self.base.wrapping_add(65537 + lane * 8192),
        }
    }

    fn play(&self, bytes: &[u8]) -> f32 {
        let command = self.packet(0, 0, bytes, 128);
        let result = run(self.handle, (&raw const command).cast());
        assert_eq!((result.error, result.frames), (S_OK, 128));
        // SAFETY: the command completed and wrote at least one sample.
        unsafe { result.output.cast::<f32>().read_unaligned() }
    }

    fn decode_mono(&self, bytes: &[u8], first: u32, count: u32) -> Vec<u8> {
        let mut command = self.packet(0, 0, bytes, count);
        command.first_frame = first;
        let result = run(self.handle, (&raw const command).cast());
        assert_eq!(
            (result.error, result.frames, result.output_length),
            (S_OK, count, 4 * count)
        );
        // SAFETY: this command completed and the next one has not been submitted.
        unsafe { std::slice::from_raw_parts(result.output, result.output_length as usize) }.to_vec()
    }
}

pub(super) fn check_first_packet(bridge: &Arc<Bridge>, packet: &[u8], expected: &[i16]) {
    let pcm: Vec<_> = expected
        .iter()
        .flat_map(|&s| (f32::from(s) / 32768.).to_le_bytes())
        .collect();
    for pure in [false, true] {
        let audio = Audio::new(Some(Arc::clone(bridge)), pure, 1, false);
        audio.activate(0, 1);
        assert_eq!(audio.decode_mono(packet, 0, FRAMES as u32), pcm);
    }
}

#[test]
fn both_backends_replace_before_trimming_and_channel_split() {
    let [a, b, _] = packets();
    for pure in [false, true] {
        let (bridge, rx) = bridge(vec![take(b'a', &a, &b, 16384)]);
        let audio = Audio::new(Some(Arc::new(bridge)), pure, 2, false);
        audio.activate(0, 2);
        let first = audio.packet(0, 0, &a, 0);
        let primed = run(audio.handle, (&raw const first).cast());
        assert_eq!((primed.error, primed.frames), (S_OK, 0));
        let next = audio.packet(0, 0, &b, 512);
        let result = run(audio.handle, (&raw const next).cast());
        assert_eq!(
            (result.error, result.frames, result.output_length),
            (S_OK, 512, 4096)
        );
        // SAFETY: these are precisely the bytes XApu reports written.
        let bytes =
            unsafe { std::slice::from_raw_parts(result.output, result.output_length as usize) };
        assert!(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .all(|word| f32::from_le_bytes(*word) == 0.5)
        );
        assert!(rx.try_recv().unwrap().replaced);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn original_decoder_stays_in_sync_through_replacement() {
    let [a, b, c] = packets();
    for pure in [false, true] {
        let (bridge, rx) = bridge(vec![take(b'a', &a, &b, 16384)]);
        let dubbed = Audio::new(Some(Arc::new(bridge)), pure, 1, false);
        let original = Audio::new(None, pure, 1, false);
        for audio in [&dubbed, &original] {
            audio.activate(0, 1);
        }
        let decode = |audio: &Audio, bytes: &[u8]| audio.decode_mono(bytes, 120, 512);
        assert_eq!(decode(&dubbed, &a), decode(&original, &a));
        assert_ne!(decode(&dubbed, &b), decode(&original, &b));
        assert_eq!(decode(&dubbed, &c), decode(&original, &c));
        assert!(rx.try_recv().unwrap().replaced);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn resets_errors_and_pool_reuse_break_the_prefix() {
    let [a, b, _] = packets();
    for pure in [false, true] {
        let (bridge, rx) = bridge(vec![take(b'a', &a, &b, 16384)]);
        let audio = Audio::new(Some(Arc::new(bridge)), pure, 1, false);
        audio.activate(0, 1);
        for case in 0..4 {
            audio.play(&a);
            match case {
                0 => {
                    assert_eq!({ run(audio.handle, &id(RESET, 0)).error }, S_OK);
                }
                1 | 2 => {
                    let bytes: &[u8] = if case == 2 { &[0xff, 0] } else { &[] };
                    let bad = audio.packet(0, 0, bytes, 1);
                    let result = run(audio.handle, (&raw const bad).cast());
                    assert_eq!(
                        { result.error },
                        if case == 2 { BAD_PACKET } else { E_INVALIDARG }
                    );
                }
                _ => {
                    assert_eq!({ run(audio.handle, &id(DEACTIVATE, 0)).error }, S_OK);
                    audio.activate(0, 1);
                }
            }
            assert_ne!(audio.play(&b), 0.5);
            assert!(rx.try_recv().is_err());
        }
        audio.play(&a);
        assert_eq!(audio.play(&b), 0.5);
        assert!(rx.try_recv().unwrap().replaced);
    }
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < end,
            "audio worker did not publish its result"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn worker_queue_preserves_interleaved_dialogue_and_completion_order() {
    use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
    let [a, b, c] = packets();
    let (book, rx) = bridge(vec![take(b'a', &a, &b, 16384), take(b'b', &a, &c, -16384)]);
    let audio = Audio::new(Some(Arc::new(book)), false, 1, true);
    let enqueue = |ptr: *const CommandId| {
        assert_eq!(
            XApuEnqueueCommand(audio.handle, ptr, std::ptr::null_mut()),
            S_OK
        );
    };
    for stream in 0..2 {
        let start = activate(stream, 1);
        enqueue((&raw const start).cast());
    }
    for (lane, bytes) in [&a, &a, &b, &c].into_iter().enumerate() {
        let mut command = audio.packet(lane, (lane % 2) as u32, bytes, 128);
        if lane == 3 {
            command.id.options = SIGNAL;
        }
        enqueue((&raw const command).cast());
    }
    // SAFETY: this connection requested a result event and is still live.
    let event = unsafe { (&*audio.handle).shared.event as windows_sys::Win32::Foundation::HANDLE };
    // SAFETY: waiting for the signal on that event before disconnect.
    assert_eq!(unsafe { WaitForSingleObject(event, 5000) }, WAIT_OBJECT_0);
    wait_for(|| XApuGetResultCount(audio.handle, std::ptr::null_mut()) == 6);
    for i in 0..6 {
        let mut out = std::mem::MaybeUninit::uninit();
        assert_eq!(apu::XApuDequeueResult(audio.handle, out.as_mut_ptr()), S_OK);
        // SAFETY: the dequeued result was initialised above.
        let result = unsafe { out.assume_init() };
        assert_eq!((result.error, result.id.stream), (S_OK, i % 2));
        if i >= 4 {
            // SAFETY: each of the last two results wrote its own output slot.
            let first = unsafe { result.output.cast::<f32>().read_unaligned() };
            assert_eq!(first, if i == 4 { 0.5 } else { -0.5 });
        }
    }
    let mut hits: Vec<_> = rx.try_iter().map(|event| event.id).collect();
    hits.sort();
    assert_eq!(hits, [[b'a'; 24], [b'b'; 24]]);
}

/// Two-packet canonical WAV matching the Studio contract, no title data.
fn publish(dir: &Path, first: &[u8], second: &[u8], value: Option<i16>) {
    let count = 2 * FRAMES - 32;
    let key = value.map(|sample| {
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + 2 * count as u32).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend(48000u32.to_le_bytes());
        wav.extend(96000u32.to_le_bytes());
        wav.extend(b"\x02\0\x10\0data");
        wav.extend((2 * count as u32).to_le_bytes());
        wav.extend(sample.to_le_bytes().repeat(count));
        let key = blake3::hash(&wav).to_string();
        fs::write(dir.join("takes").join(format!("{key}.wav")), wav).unwrap();
        key
    });
    let stamps = [first, second].map(|bytes| {
        serde_json::json!({
            "hash": blake3::hash(bytes).to_string(), "frames": FRAMES,
        })
    });
    let table = serde_json::json!({"version":1,"entries":[{
        "id":"a".repeat(24),"skip":32,"samples":count,"packets":stamps,"take":key
    }]});
    let tmp = dir.join("next.json");
    let text = if value.is_some_and(|v| v < 0) {
        format!("{table:#}")
    } else {
        table.to_string()
    };
    fs::write(&tmp, text).unwrap();
    fs::rename(tmp, dir.join("current.json")).unwrap();
}

#[test]
fn reload_shares_validated_pcm_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("takes")).unwrap();
    let [a, b, _] = packets();
    publish(dir, &a, &b, Some(123));
    let first = files::load(dir).unwrap();
    let second = files::reload(dir, &first, 0).unwrap();
    let old = first.0[0].samples.as_ref().unwrap();
    assert!(Arc::ptr_eq(old, second.0[0].samples.as_ref().unwrap()));
    let file = fs::read_dir(dir.join("takes"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(file, b"broken").unwrap();
    assert!(files::reload(dir, &second, 0).is_err());
    publish(dir, &a, &b, Some(456));
    let changed = files::reload(dir, &second, 0).unwrap();
    assert_eq!(changed.0[0].samples.as_ref().unwrap()[0], 456);
    assert_eq!(old[0], 123);
}

#[test]
fn playback_only_reloads_without_creating_any_journals() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("takes")).unwrap();
    let [a, b, _] = packets();
    publish(dir, &a, &b, Some(16384));
    let bridge = files::preload(dir.to_owned(), false).unwrap();
    assert!(bridge.events.is_none());
    let audio = Audio::new(Some(Arc::clone(&bridge)), false, 1, false);
    audio.activate(0, 1);
    // Cross the two-retired-editions limit. Even without reports, the
    // publisher must release unpinned books and continue accepting changes.
    for next in [None, Some(-16384), Some(16384)] {
        let current = bridge.book.read().unwrap().active.0[0]
            .samples
            .as_ref()
            .map(|pcm| pcm[0]);
        audio.play(&a);
        let tail = audio.play(&b);
        if let Some(value) = current {
            assert_eq!(tail, f32::from(value) / 32768.);
        } else {
            assert!(tail.abs() < 0.3);
        }
        publish(dir, &a, &b, next);
        wait_for(|| {
            bridge.book.read().unwrap().active.0[0]
                .samples
                .as_ref()
                .map(|pcm| pcm[0])
                == next
        });
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }
}

#[test]
fn publication_while_playing_pins_the_take_then_switches_and_restores_original() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("takes")).unwrap();
    let [a, b, _] = packets();
    publish(dir, &a, &b, Some(16384));
    let bridge = files::preload(dir.to_owned(), true).unwrap();
    let audio = Audio::new(Some(Arc::clone(&bridge)), false, 1, false);
    audio.activate(0, 1);
    audio.play(&a);
    publish(dir, &a, &b, Some(-16384));
    wait_for(|| {
        bridge.book.read().unwrap().active.0[0]
            .samples
            .as_ref()
            .unwrap()[0]
            == -16384
    });
    assert_eq!(audio.play(&b), 0.5);
    audio.play(&a);
    assert_eq!(audio.play(&b), -0.5);
    publish(dir, &a, &b, None);
    wait_for(|| bridge.book.read().unwrap().active.0[0].samples.is_none());
    audio.play(&a);
    assert!(audio.play(&b).abs() < 0.3);
    wait_for(|| {
        fs::read(dir.join("missing.jsonl"))
            .ok()
            .is_some_and(|bytes| bytes.ends_with(b"\n"))
    });
    let miss: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("missing.jsonl")).unwrap()).unwrap();
    assert_eq!(miss["id"], "a".repeat(24));
    assert_eq!(miss["seq"], 3);
    // Both replaced tails are counted, including the take that was retired
    // between its first and second packets. Each line produced one event.
    wait_for(|| {
        let Ok(rows) = fs::read_to_string(dir.join("playback.jsonl")) else {
            return false;
        };
        let (mut starts, mut samples, mut mono) = (0u64, 0u64, 0u64);
        for line in rows.lines() {
            let Ok(stats) = serde_json::from_str::<serde_json::Value>(line) else {
                return false;
            };
            mono += stats["mono"].as_u64().unwrap();
            for entry in stats["routes"].as_array().unwrap() {
                starts += entry["starts"].as_u64().unwrap();
                samples += entry["dub_frames"].as_u64().unwrap();
            }
        }
        (starts, samples, mono) == (3, 2 * FRAMES as u64, 6)
    });
}
