# D3D12 frame capture and isolated replay

Requires the external RenderDoc Python module matching the interpreter and a supported D3D12 adapter. Use a dedicated local diagnostic run. Start the runtime under RenderDoc with capture support enabled, leave the target connection available, and note the local target identifier and process ID. Use one requesting client and an existing session directory. The target must keep presenting.

Use a trusted interpreter with the bindings installed in its environment. Isolated mode ignores PYTHONPATH. Set --source-dir to the exact local directory where RenderDoc writes captures. Replay only your own trusted files. The timeout bounds polling and cannot interrupt blocking native calls.

    python -I scripts/vodka_replay.py --session logs/run1 capture --source-dir captures --ident 38920 --pid 1234
    python -I scripts/vodka_replay.py --session logs/run1 replay frame-23-EXAMPLE.rdc --loops 3

Replace both IDs and the filename with actual values. The capture command requests one frame, saves the local RDC in the session and prints its filename. Replay opens that file after the game exits, resets the event position for each iteration and advances through the last action. Each invocation leaves a JSON summary. Host replay duration includes driver and API work. Use a GPU profiler for per-pass GPU timing.

Capture can stall rendering, consume substantial memory and expose scene assets in the RDC. Keep it local. Unsupported D3D12 extensions, vendor frame generation or protected content may prevent capture or replay. A capture stores graphics commands and resources. It cannot reproduce CPU scheduling or guarantee the original device removal. The normal VODKA build and shader caches require no changes.
