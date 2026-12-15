//! truekeys-host: what the keyboard & mouse runtime needs from Windows and from the game image, with
//! no imports of its own (functions are found at run time, see [`win`]).
//!
//! Besides the runtime's plumbing (allocator, files, log, call-site redirects), it offers the
//! small host API the controls (truekeys-controls) are written against: [`hooks`], [`host`], [`sys`],
//! [`keys`], [`hash`] and [`game`]. The controls (truekeys-controls) are written against
//! these.
//!
//! Written from the public PE / Win32 documentation; no third-party code.

#![cfg_attr(not(feature = "vodka"), no_std)]
// The memory functions in mem.rs are the C runtime's, on purpose (none is linked).
#![allow(clashing_extern_declarations)]

extern crate alloc;

pub mod coexist;
pub mod fs;
pub mod heap;
pub mod hook;
pub mod lock;
pub mod log;
// VODKA links the C runtime: its own memcpy and, above all, the no-op
// __CxxFrameHandler3 would replace the CRT's and stop Rust unwinding.
#[cfg(not(feature = "vodka"))]
pub mod mem;
pub mod native;
pub mod win;

pub mod game;
pub mod hash;
pub mod hooks;
pub mod os;
pub mod keys;
pub mod watch;
pub mod sys;
