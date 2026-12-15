# Live level meters for every GTA 6 audio channel (mix group), fed by the
# VODKA with LARP_MIXLOG=1 over UDP 127.0.0.1:47800, 20 times a second.
# Click a channel to SOLO it: the main output goes quiet and only that channel plays,
# on the DualSense speaker (VODKA listens on UDP 127.0.0.1:47801).
import math, socket, struct, time, tkinter as tk

PORT = 47800
SOLO_PORT = 47801
NAMES = {
    0: 'Bed Channels', 1: 'Radio', 2: 'SFX Mix', 3: 'Speech', 4: 'Filtered Bandpass',
    5: 'Spatial Reverb', 11: 'Delay Reflection', 12: 'Veh Reflections', 13: 'Public Announce',
    78: 'Scanner Pos', 79: 'Scanner FE', 112: 'Music', 125: 'HdSt (headset)',
    126: 'PadHaptics', 127: 'Arcade Game FE', 128: 'Arcade Game',
}
for i in range(14, 46):
    NAMES.setdefault(i, 'mono pool')
for i in range(117, 125):
    NAMES.setdefault(i, 'voices (GPS/phone/scanner)')

SUBS = 16  # Bed Channels (group 0) split into its channels, rows after the groups
EXTRA = SUBS + 1  # ...then the ringtone (Bed minus SFX Mix and Speech)


def solo_code(row):
    """Row -> what VODKA solos: a group index, or 1000 + a Bed Channels channel."""
    if row == count + SUBS:
        return 2000
    return 1000 + (row - count) if row >= count else row


def row_name(row):
    if row == count + SUBS:
        return 'RING Bed - SFX - Speech'
    if row >= count:
        return f'0.{row - count} Bed sub {row - count}'
    return f'{row:3d} {NAMES.get(row, "")}'


FLOOR_DB = -60.0
COLS = 4
ROW_H = 17
BAR_W = 150
LABEL_W = 170
COL_W = LABEL_W + BAR_W + 60

sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.bind(('127.0.0.1', PORT))
sock.setblocking(False)
out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)

root = tk.Tk()
root.title('GTA 6 channel meters')
root.configure(bg='#111')
root.geometry('1100x160+40+40')
root.attributes('-topmost', True)  # stays above the game
top = tk.Frame(root, bg='#111')
top.pack(fill='x', padx=8, pady=(6, 2))
status = tk.Label(top, text='Waiting for the game (VODKA with LARP_MIXLOG=1)...',
                  fg='#ccc', bg='#111', anchor='w', font=('Segoe UI', 10))
status.pack(side='left')
unsolo_btn = tk.Button(top, text='Unsolo', command=lambda: set_solo(-1))
unsolo_btn.pack(side='right')
solo_label = tk.Label(top, text='', fg='#ff66ff', bg='#111', font=('Segoe UI', 10, 'bold'))
solo_label.pack(side='right', padx=10)
hint = tk.Label(root, text='Click a channel to SOLO it: the main output goes quiet and only that channel plays '
                'on the controller speaker. Click it again (or Unsolo) to stop.   '
                'Bright bar = sounding now, white tick = peak in last 3 s, yellow = seconds since loud.',
                fg='#888', bg='#111', anchor='w', font=('Segoe UI', 9))
hint.pack(fill='x', padx=8)
canvas = tk.Canvas(root, bg='#111', highlightthickness=0)
canvas.pack(fill='both', expand=True, padx=8, pady=6)

count = 0
level = [FLOOR_DB] * 300
hold = [(FLOOR_DB, 0.0)] * 300
last_loud = [0.0] * 300
items = {}
last_packet = 0.0
solo = -1


def db(x):
    return FLOOR_DB if x <= 1e-6 else max(FLOOR_DB, 20 * math.log10(x))


def set_solo(row):
    global solo
    solo = -1 if row == solo else row
    code = -1 if solo < 0 else solo_code(solo)
    out.sendto(b'SOLO' + struct.pack('<h', code), ('127.0.0.1', SOLO_PORT))
    solo_label.config(text='' if solo < 0 else f'SOLO: {row_name(solo).strip()}')


def layout(n):
    n += EXTRA
    canvas.delete('all')
    items.clear()
    rows = (n + COLS - 1) // COLS
    canvas.config(width=COLS * COL_W, height=rows * ROW_H + 4)
    root.geometry(f'{COLS * COL_W + 16}x{min(rows * ROW_H + 90, 1000)}')
    for g in range(n):
        col, row = divmod(g, rows)
        x, y = col * COL_W, row * ROW_H
        hit = canvas.create_rectangle(x, y, x + COL_W - 4, y + ROW_H, fill='#111', outline='')
        t = canvas.create_text(x + 2, y + ROW_H / 2, text=row_name(g), anchor='w',
                               fill='#999', font=('Consolas', 9))
        bg = canvas.create_rectangle(x + LABEL_W, y + 3, x + LABEL_W + BAR_W, y + ROW_H - 3,
                                     fill='#222', outline='')
        bar = canvas.create_rectangle(x + LABEL_W, y + 3, x + LABEL_W, y + ROW_H - 3,
                                      fill='#2a2', outline='')
        tick = canvas.create_line(x + LABEL_W, y + 2, x + LABEL_W, y + ROW_H - 2, fill='#fff')
        txt = canvas.create_text(x + LABEL_W + BAR_W + 6, y + ROW_H / 2, text='', anchor='w',
                                 fill='#cc4', font=('Consolas', 9))
        for item in (hit, t, bg, bar, tick, txt):
            canvas.tag_bind(item, '<Button-1>', lambda e, g=g: set_solo(g))
        items[g] = (hit, t, bar, tick, txt, x, y)


def tick():
    global count, last_packet
    now = time.time()
    got = None
    while True:
        try:
            data, _ = sock.recvfrom(4096)
        except (BlockingIOError, OSError):
            break
        if data[:4] == b'MIX1':
            got = data
    if got:
        n = struct.unpack_from('<H', got, 4)[0]
        peaks = list(struct.unpack_from(f'<{n}f', got, 6))
        at = 6 + 4 * n
        subs = [0.0] * EXTRA
        if len(got) >= at + 2:
            k = min(struct.unpack_from('<H', got, at)[0], SUBS)
            subs[:k] = struct.unpack_from(f'<{k}f', got, at + 2)
            at += 2 + 4 * k
            if len(got) >= at + 6:
                subs[SUBS] = struct.unpack_from('<f', got, at + 2)[0]
        if n != count:
            count = n
            layout(n)
        peaks += subs
        for g, p in enumerate(peaks):
            d = db(p)
            level[g] = max(d, level[g] - 3.0)
            if d >= hold[g][0] or now - hold[g][1] > 3:
                hold[g] = (d, now)
            if d > -40:
                last_loud[g] = now
        last_packet = now
    if count:
        live = now - last_packet < 1
        status.config(text=f'{count} channels' + ('' if live else '  (no data - game paused or closed)'))
        for g in range(count + EXTRA):
            hit, t, bar, tk_, txt, x, y = items[g]
            if not got:
                level[g] = max(FLOOR_DB, level[g] - 3.0)
            frac = (level[g] - FLOOR_DB) / -FLOOR_DB
            w = BAR_W * max(0.0, min(1.0, frac))
            colour = '#3f3' if level[g] > -12 else '#2a2' if level[g] > -30 else '#164'
            canvas.coords(bar, x + LABEL_W, y + 3, x + LABEL_W + w, y + ROW_H - 3)
            canvas.itemconfig(bar, fill=colour)
            hf = (hold[g][0] - FLOOR_DB) / -FLOOR_DB if now - hold[g][1] <= 3 else 0
            hx = x + LABEL_W + BAR_W * max(0.0, min(1.0, hf))
            canvas.coords(tk_, hx, y + 2, hx, y + ROW_H - 2)
            ago = now - last_loud[g]
            canvas.itemconfig(txt, text=(f'{ago:4.1f}s' if last_loud[g] and ago < 60 else ''))
            canvas.itemconfig(hit, fill='#402040' if g == solo else '#111')
            active = level[g] > -40
            canvas.itemconfig(t, fill='#ff66ff' if g == solo else '#fff' if active else '#777')
    root.after(50, tick)


def on_close():
    if solo >= 0:
        out.sendto(b'SOLO' + struct.pack('<h', -1), ('127.0.0.1', SOLO_PORT))
    root.destroy()


root.protocol('WM_DELETE_WINDOW', on_close)
tick()
root.mainloop()
