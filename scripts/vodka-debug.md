# Session diagnostics

Run with Python 3.10+ from the installation directory. Use a fresh session directory for each run and one game at a time.

    python scripts/vodka_debug.py --session logs/run1 watch .\vodka-launcher.exe
    python scripts/vodka_debug.py --session logs/run1 status
    python scripts/vodka_debug.py --session logs/run1 capture
    python scripts/vodka_debug.py --session logs/run1 last-crash

Use the first command with the launcher closed. Start Play once and close the launcher after Play exits. The other commands run in a second terminal. Pass an absolute executable path if the current directory differs from --root. For a custom data directory pass --data before the action. A direct runtime command also works after watch. A bare watch follows new log bytes until Ctrl+C. An already-running game needs LARP_CAPTURE pointing at the session's captures directory at startup for requests to work. A request creates now. Check the resulting image for completion. Capture can affect performance.

Watch emits JSON lines with byte offsets. The session stores new log bytes, any child console output and a final index with Windows event metadata, missing sources and the latest autosave metadata. Windows events are time-correlated and can involve other applications. Review local artifacts before sharing. Without --session, last-crash reads the current installation's crash history. Exit 1 means no record was found.

With a runtime that supports flight history, add --flights before watch to request detailed DRED and create the flight-history marker before launching. This changes timing. The runtime samples list resources and attaches matching rows to the crash report. Empty flight_history means no matching evidence was recorded.

Test with python scripts/tests/test_vodka_debug.py.

## Privacy and process lifetime

Use a private session folder. Sessions can include launcher and crash log excerpts,
local paths, Windows event metadata, autosave metadata and captured images.
Review these before sharing. The watcher reads the title folder under the data
directory (default 7952987A, override with --title) without copying save contents.
Ctrl+C stops collection. A child launched by watch gets three seconds to exit
before termination. Use watch without a command to observe an independent process.
