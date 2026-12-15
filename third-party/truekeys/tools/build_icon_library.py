#!/usr/bin/env python3
"""Builds the button-icon library from scratch: out/input_icons_truekeys.gfx.

  tools/build_icon_library.py [--keycaps assets/keycaps] [--kenney assets/kenney] [--out out]

Nothing here comes from the game's own icon library (this never opens it). From the game we only
take what it looks icons up by: the class names (`platform_xbsx.input_icons.Main_Button_<N>`,
`platform_xbsx.input_icons.Main`, base class `mx.core.SpriteAsset`), the icon numbers and the
64x64 icon size. Everything else is ours:

* Pictures (all CC0, www.kenney.nl "Input Prompts" 1.5a, and our own drawings):
  - the 20 pad icons a controller shows (D-pad, face buttons, bumpers, triggers, stick presses,
    menu / view): Kenney's Xbox Series set, labels filled dark so they read on any background;
  - the 18 stick icons (12-15, 17-20, 58 left; 21-24, 26-29, 59 right): keyboard & mouse
    pictures (assets/keycaps/sticks: W A S D keycaps, the mouse);
  - extra pictures, `Main_Button_2000`...: a prompt standing for more than one key (the scroll
    wheel);
  - the keycaps, `Main_Button_<1000 + i>` for keycap i of assets/keycaps/glyphs.bin (Kenney keyboard &
    mouse, our numpad): the runtime swaps a prompt's pad icon numbers for these.
* The movie (header, bitmaps, shapes, sprites, exports, symbol classes) is written from the
  public SWF / Scaleform GFx file format.
* The scripts are written by the small AVM2 (ABC) writer below, from Adobe's public AVM2
  overview: `Main` (a Sprite with a static `Button_N : Class` per pad icon), an empty
  `mx.core.SpriteAsset`, and an empty class per icon.

Writes <out>/input_icons_truekeys.gfx and <out>/input_icons_truekeys.txt (class -> picture).
"""
import argparse, os, struct, sys, zlib

from PIL import Image, ImageDraw, ImageOps

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

PKG = 'platform_xbsx.input_icons'
ICON = 64                  # px, the game's icon size
KEYCAP_BASE = 1000

# The pad icons: game icon number -> Kenney "Xbox Series/Default" picture.
PAD = {
    4: 'xbox_dpad_up', 5: 'xbox_dpad_down', 6: 'xbox_dpad_left', 7: 'xbox_dpad_right',
    8: 'xbox_dpad', 9: 'xbox_dpad_all', 10: 'xbox_dpad_horizontal', 11: 'xbox_dpad_vertical',
    16: 'xbox_stick_l_press', 25: 'xbox_stick_r_press',
    30: 'xbox_button_a', 31: 'xbox_button_b', 32: 'xbox_button_x', 33: 'xbox_button_y',
    34: 'xbox_lb', 35: 'xbox_lt', 36: 'xbox_rb', 37: 'xbox_rt',
    38: 'xbox_button_menu', 39: 'xbox_button_view',
}
# The stick icons, drawn for keyboard & mouse by make_stick_icons.py (glyphs/sticks/<N>.png).
STICKS = [12, 13, 14, 15, 17, 18, 19, 20, 58, 21, 22, 23, 24, 26, 27, 28, 29, 59]
# Our own icons for prompts that stand for more than one key (2000 + ...): Kenney
# "Keyboard & Mouse/Default" pictures. The runtime gives these to the tokens it knows them for.
EXTRA = {
    2000: 'mouse_scroll_vertical',   # the scroll wheel (the item style switch, while the weapon wheel is held)
    2001: ('mouse_right', 'mouse_scroll'),   # right button held + wheel (the radio menu's rail)
    2002: {'pair': ('keycap:W', 'mouse_scroll_vertical')},   # W held + wheel (the throttle level)
    2003: {'pair': ('keycap:Left', 'keycap:Right')},   # Left / Right arrows (the phone photos' previous / next image)
    2004: ('mouse_right', 'mirror:mouse_right'),   # both buttons held (the gym's lift: LT + RT)
    # A button held while the mouse moves (the safe drill's two gauges: a level for each trigger).
    2005: {'stick': 27, 'lit': 'right'},   # right button + up / down
    2006: {'stick': 28, 'lit': 'left'},    # left button + sideways
    2007: {'stick': 27, 'lit': 'left'},
    2008: {'stick': 28, 'lit': 'right'},
    2009: {'pair': ('keycap:Up', 'keycap:Down')},   # Up / Down arrows (a worn item's style switch: "ways to wear")
}
# Every icon number the game's library has (Main's statics), in order.
GAME_ICONS = sorted(list(PAD) + STICKS)


# --- Pictures ----------------------------------------------------------------------------------

def solid(im):
    """Kenney's art has see-through labels: fill what the outside can't reach with dark ink."""
    w, h = im.size
    outside = im.split()[3].point(lambda v: 255 if v > 40 else 0)
    for seed in ((0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)):
        if outside.getpixel(seed) == 0:
            ImageDraw.floodfill(outside, seed, 128)
    holes = outside.point(lambda v: 255 if v == 0 else 0)
    out = Image.new('RGBA', (w, h), (0, 0, 0, 0))
    out.paste(Image.new('RGBA', (w, h), (24, 24, 28, 255)), (0, 0), holes)
    out.alpha_composite(im)
    return out


def bigger(im, scale=1.2):
    """The picture's content scaled up (at most to fit) and centred, as the keycaps are."""
    box = im.getbbox()
    if not box:
        return im
    part = im.crop(box)
    f = min(scale, (im.width - 2) / part.width, (im.height - 2) / part.height)
    part = part.resize((max(1, round(part.width * f)), max(1, round(part.height * f))), Image.LANCZOS)
    out = Image.new('RGBA', im.size, (0, 0, 0, 0))
    out.alpha_composite(part, ((im.width - part.width) // 2, (im.height - part.height) // 2))
    return out


def part_image(keyboard, part):
    """A Kenney keyboard & mouse picture; `mirror:<name>` flipped left to right (the mouse is
    symmetric: the right button lit, mirrored, is the left button lit)."""
    if part.startswith('mirror:'):
        return ImageOps.mirror(part_image(keyboard, part[len('mirror:'):]))
    return Image.open(os.path.join(keyboard, part + '.png')).convert('RGBA')


def lit(*ims):
    """Kenney mouse pictures of the same mouse, each with one part lit (red): one mouse with all
    those parts lit (e.g. right button + wheel)."""
    out = ims[0].copy()
    px = out.load()
    for im in ims[1:]:
        src = im.load()
        for y in range(min(out.height, im.height)):
            for x in range(min(out.width, im.width)):
                r, g, _, a = src[x, y]
                if a > 0 and r > 150 and g < 120:
                    px[x, y] = src[x, y]
    return out


def button_lit(im, side):
    """One of our mouse-with-arrows pictures (sticks/) with its left or right button in the red of
    Kenney's lit buttons."""
    out = im.convert('RGBA')
    px = out.load()
    # The button: the first visible patch from the top, that side of the middle and off the arrow.
    x = out.width // 2 + (9 if side == 'right' else -9)
    y = next(y for y in range(out.height) if px[x, y][3] > 200)
    todo, seen = [(x, y)], set()
    while todo:
        x, y = todo.pop()
        if (x, y) in seen or not (0 <= x < out.width and 0 <= y < out.height) or px[x, y][3] <= 60:
            continue
        seen.add((x, y))
        todo += [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
    if not 20 <= len(seen) <= 200:
        sys.exit(f'the mouse picture\'s {side} button is not a patch of its own ({len(seen)} pixels)')
    for x, y in {(x + i, y + j) for x, y in seen for i in (-1, 0, 1) for j in (-1, 0, 1)}:
        if 0 < px[x, y][3] and ((x, y) in seen or px[x, y][3] <= 60):
            px[x, y] = (231, 50, 70, px[x, y][3])
    return out


def pair(left, right, right_h=46):
    """Two pictures side by side in one icon (a key and the mouse part used with it, or two keys at
    one height)."""
    left, right = (im.convert('RGBA').crop(im.convert('RGBA').getbbox()) for im in (left, right))
    def to_h(im, h):
        return im.resize((max(1, round(im.width * h / im.height)), h), Image.LANCZOS)
    a, b = to_h(left, 40), to_h(right, right_h)
    if a.width + 1 + b.width > ICON - 2:
        f = (ICON - 2) / (a.width + 1 + b.width)
        a, b = to_h(left, round(40 * f)), to_h(right, round(right_h * f))
    out = Image.new('RGBA', (ICON, ICON), (0, 0, 0, 0))
    x = (ICON - (a.width + 1 + b.width)) // 2
    out.alpha_composite(a, (x, (ICON - a.height) // 2))
    out.alpha_composite(b, (x + a.width + 1, (ICON - b.height) // 2))
    return out


def fit(im):
    im = im.convert('RGBA')
    return im if im.size == (ICON, ICON) else im.resize((ICON, ICON), Image.LANCZOS)


def glyph_order(glyphs_dir):
    """Keycap names in glyphs.bin order (the runtime numbers keycaps the same way)."""
    b = open(os.path.join(glyphs_dir, 'glyphs.bin'), 'rb').read()
    if b[:4] != b'KGLY':
        sys.exit('glyphs.bin: not a keycap set')
    count, size = struct.unpack_from('<HH', b, 4)
    names, at = [], 8
    for _ in range(count):
        names.append(b[at:at + 16].rstrip(b'\0').decode())
        at += 16 + size * size * 4
    return names


def pictures(glyphs, pack):
    """[(icon number, image, where it came from)] for every class of the library."""
    out = []
    xbox = os.path.join(pack, 'Xbox Series')
    for n, name in PAD.items():
        path = os.path.join(xbox, name + '.png')
        if not os.path.exists(path):
            sys.exit(f'{path} missing')
        out.append((n, fit(bigger(solid(Image.open(path).convert('RGBA')))), f'Kenney Xbox Series {name}'))
    for n in STICKS:
        path = os.path.join(glyphs, 'sticks', f'{n}.png')
        if not os.path.exists(path):
            sys.exit(f'{path} missing')
        out.append((n, fit(Image.open(path)), f'stick (keyboard & mouse) sticks/{n}.png'))
    keyboard = os.path.join(pack, 'Keyboard & Mouse')
    for n, name in EXTRA.items():
        if isinstance(name, dict) and 'stick' in name:
            img = button_lit(Image.open(os.path.join(glyphs, 'sticks', f"{name['stick']}.png")), name['lit'])
            out.append((n, fit(solid(img)), f"sticks/{name['stick']}.png, {name['lit']} button lit"))
            continue
        if isinstance(name, dict):
            parts = [Image.open(os.path.join(glyphs, p[len('keycap:'):] + '.png')) if p.startswith('keycap:')
                     else Image.open(os.path.join(keyboard, p + '.png')) for p in name['pair']]
            keys = all(p.startswith('keycap:') for p in name['pair'])
            out.append((n, fit(pair(*parts, right_h=40 if keys else 46)), ' + '.join(name['pair'])))
            continue
        if isinstance(name, tuple):
            img = lit(*(part_image(keyboard, part) for part in name))
            name = ' + '.join(name)
        else:
            img = Image.open(os.path.join(keyboard, name + '.png')).convert('RGBA')
        out.append((n, fit(bigger(solid(img))), f'Kenney Keyboard & Mouse {name}'))
    for i, name in enumerate(glyph_order(glyphs)):
        out.append((KEYCAP_BASE + i, fit(Image.open(os.path.join(glyphs, f'{name}.png'))), f'keycap {name}'))
    return sorted(out, key=lambda e: e[0])


# --- SWF / GFX tags ----------------------------------------------------------------------------

class Bits:
    def __init__(self):
        self.out, self.acc, self.n = bytearray(), 0, 0

    def ub(self, v, n):
        for i in range(n - 1, -1, -1):
            self.acc = (self.acc << 1) | ((v >> i) & 1)
            self.n += 1
            if self.n == 8:
                self.out.append(self.acc)
                self.acc = self.n = 0

    def sb(self, v, n):
        self.ub(v & ((1 << n) - 1), n)

    def done(self):
        if self.n:
            self.out.append(self.acc << (8 - self.n))
            self.acc = self.n = 0
        return bytes(self.out)


def sbits(*vals):
    n = 1
    for v in vals:
        while not (-(1 << (n - 1)) <= v < (1 << (n - 1))):
            n += 1
    return n


def rect(x0, x1, y0, y1):
    w = Bits()
    n = sbits(x0, x1, y0, y1)
    w.ub(n, 5)
    for v in (x0, x1, y0, y1):
        w.sb(v, n)
    return w.done()


def matrix(scale=None):
    w = Bits()
    if scale is None:
        w.ub(0, 1)
    else:
        v = int(round(scale * 65536))
        n = sbits(v)
        w.ub(1, 1); w.ub(n, 5); w.sb(v, n); w.sb(v, n)
    w.ub(0, 1)   # no rotation
    w.ub(0, 5)   # no translation
    return w.done()


def tag(code, body):
    if len(body) < 0x3f and code not in (36, 20, 21, 35):
        return struct.pack('<H', (code << 6) | len(body)) + body
    return struct.pack('<HI', (code << 6) | 0x3f, len(body)) + body


def cstr(s):
    return s.encode() + b'\0'


def bitmap(cid, img):
    """DefineBitsLossless2: premultiplied ARGB, zlib."""
    px = bytearray()
    for r, g, b, a in (img.get_flattened_data() if hasattr(img, "get_flattened_data") else img.getdata()):
        px += bytes((a, r * a // 255, g * a // 255, b * a // 255))
    return tag(36, struct.pack('<HBHH', cid, 5, img.width, img.height) + zlib.compress(bytes(px), 9))


def outline(img):
    """The picture's visible pixels (alpha > 0) as closed pixel-edge loops, [[(x, y), ...]],
    each turning clockwise on screen around what it encloses (holes the other way), so the
    inside is always on an edge's right: one fill style on that side draws exactly the picture."""
    w, h = img.size
    alpha = img.split()[3].load()
    inside = lambda x, y: 0 <= x < w and 0 <= y < h and alpha[x, y] > 0
    nxt = {}   # start point -> [end points] of unit edges with the inside on their right
    def edge(a, b):
        nxt.setdefault(a, []).append(b)
    for y in range(h):
        for x in range(w):
            if not inside(x, y):
                continue
            if not inside(x, y - 1):
                edge((x, y), (x + 1, y))
            if not inside(x + 1, y):
                edge((x + 1, y), (x + 1, y + 1))
            if not inside(x, y + 1):
                edge((x + 1, y + 1), (x, y + 1))
            if not inside(x - 1, y):
                edge((x, y + 1), (x, y))
    loops = []
    while nxt:
        start = next(iter(nxt))
        pts, at = [start], start
        while True:
            outs = nxt[at]
            b = outs.pop()
            if not outs:
                del nxt[at]
            at = b
            if at == start:
                break
            pts.append(at)
        # Merge straight runs: keep only the corners.
        corners = [p for i, p in enumerate(pts)
                   if (pts[i - 1][0] - p[0], pts[i - 1][1] - p[1]) != (p[0] - pts[(i + 1) % len(pts)][0], p[1] - pts[(i + 1) % len(pts)][1])]
        loops.append(corners)
    return loops


def shape(sid, bid, img):
    """DefineShape3: the picture's outline (see outline) filled with bitmap `bid`, so nothing
    outside the picture is drawn (a press effect that recolours the icon has no square to paint).
    One bitmap pixel = 20 twips: the shape is the picture's size."""
    t = img.width * 20
    body = struct.pack('<H', sid) + rect(0, t, 0, img.height * 20)
    body += bytes([1, 0x41]) + struct.pack('<H', bid) + matrix(20.0)   # 1 fill: clipped bitmap
    body += bytes([0])                                                # no line styles
    w = Bits()
    w.ub(1, 4); w.ub(0, 4)                                            # 1 fill bit, 0 line bits
    first = True
    for loop in outline(img):
        x0, y0 = loop[0]
        # Style change: move to the loop's start (and pick fill style 1 the first time).
        w.ub(0, 1); w.ub(0b00101 if first else 0b00001, 5)
        n = sbits(x0 * 20, y0 * 20); w.ub(n, 5); w.sb(x0 * 20, n); w.sb(y0 * 20, n)
        if first:
            w.ub(1, 1)
            first = False
        px, py = x0, y0
        for x, y in loop[1:] + [loop[0]]:
            dx, dy = (x - px) * 20, (y - py) * 20
            w.ub(1, 1); w.ub(1, 1)                                    # straight edge
            n = max(sbits(dx, dy), 2); w.ub(n - 2, 4)
            w.ub(0, 1)                                                # horizontal or vertical
            if dx:
                w.ub(0, 1); w.sb(dx, n)
            else:
                w.ub(1, 1); w.sb(dy, n)
            px, py = x, y
    w.ub(0, 1); w.ub(0, 5)                                            # end
    return tag(32, body + w.done())


def sprite(spid, shid):
    inner = tag(26, bytes([0x06]) + struct.pack('<HH', 1, shid) + matrix())   # PlaceObject2
    inner += tag(1, b'') + tag(0, b'')
    return tag(39, struct.pack('<HH', spid, 1) + inner)


def exporter_info(name):
    """Scaleform's ExporterInfo tag (1000): version 4.1, no flags, default bitmap format."""
    n = name.encode()
    return tag(1000, struct.pack('<HIH', 0x0401, 0, 0x0E) + bytes([0]) + bytes([len(n)]) + n + bytes([0]))


# --- AVM2 (ABC) --------------------------------------------------------------------------------

def u30(v):
    out = bytearray()
    while True:
        b = v & 0x7F
        v >>= 7
        if v:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


class Abc:
    """A minimal ABC (AVM2 bytecode) file: constant pools, methods, classes and scripts."""

    PACKAGE = 0x16      # namespace kinds
    QNAME = 0x07        # multiname kind
    SEALED = 0x01       # instance flag
    TRAIT_CLASS, TRAIT_CONST = 4, 6

    def __init__(self):
        self.strings, self.namespaces, self.multinames = [], [], []
        self.methods, self.bodies, self.instances, self.classes, self.scripts = [], [], [], [], []

    def string(self, s):
        b = s.encode()
        if b not in self.strings:
            self.strings.append(b)
        return self.strings.index(b) + 1

    def ns(self, package):
        e = (self.PACKAGE, self.string(package))
        if e not in self.namespaces:
            self.namespaces.append(e)
        return self.namespaces.index(e) + 1

    def qname(self, full):
        """`pkg.Name` (or `Name`) as a QName multiname."""
        pkg, _, name = full.rpartition('.')
        e = (self.QNAME, self.ns(pkg), self.string(name))
        if e not in self.multinames:
            self.multinames.append(e)
        return self.multinames.index(e) + 1

    def method(self, code, max_stack, init_scope, max_scope):
        m = len(self.methods)
        self.methods.append(m)
        self.bodies.append((m, max_stack, 1, init_scope, max_scope, bytes(code)))
        return m

    def define(self, full, chain, statics=()):
        """Class `full` extending chain[-1] (chain: every ancestor from Object down, all of them
        defined here or built in). `statics`: [(name, class to hold)] public static Class
        constants, set by the class initializer. Instances do nothing but construct their super."""
        d = len(chain)
        name, sup = self.qname(full), self.qname(chain[-1])
        iinit = self.method([0xD0, 0x30, 0xD0, 0x49, 0x00, 0x47], 1, d + 3, d + 4)   # super(); return
        code = bytearray([0xD0, 0x30])
        traits = []
        for slot, (sname, held) in enumerate(statics, 1):
            mn = self.qname(sname)
            code += bytes([0x5E]) + u30(mn) + bytes([0x60]) + u30(self.qname(held)) + bytes([0x68]) + u30(mn)
            traits.append((mn, self.TRAIT_CONST, slot, self.qname('Class')))
        code += bytes([0x47])
        cinit = self.method(code, 2 if statics else 1, d + 2, d + 3)
        index = len(self.instances)
        self.instances.append((name, sup, iinit))
        self.classes.append((cinit, traits))
        # The script that creates the class: the scope chain of its ancestors, newclass, publish.
        s = bytearray([0xD0, 0x30, 0x65, 0x00])                      # global object
        for c in chain:
            s += bytes([0x60]) + u30(self.qname(c)) + bytes([0x30])  # getlex, pushscope
        s += bytes([0x60]) + u30(sup) + bytes([0x58]) + u30(index)   # getlex super, newclass
        s += bytes([0x1D]) * d                                       # popscope
        s += bytes([0x68]) + u30(name) + bytes([0x47])               # initproperty, return
        init = self.method(s, 2, 1, d + 2)
        self.scripts.append((init, name, index))

    def bytes(self):
        o = bytearray(struct.pack('<HH', 16, 46))                    # minor 16, major 46
        o += u30(0) + u30(0) + u30(0)                                # no ints, uints, doubles
        o += u30(len(self.strings) + 1)
        for s in self.strings:
            o += u30(len(s)) + s
        o += u30(len(self.namespaces) + 1)
        for k, s in self.namespaces:
            o += bytes([k]) + u30(s)
        o += u30(0)                                                  # no namespace sets
        o += u30(len(self.multinames) + 1)
        for k, n, s in self.multinames:
            o += bytes([k]) + u30(n) + u30(s)
        o += u30(len(self.methods))
        for _ in self.methods:
            o += u30(0) + u30(0) + u30(0) + bytes([0])               # no params, any, no name
        o += u30(0)                                                  # no metadata
        o += u30(len(self.instances))
        for name, sup, iinit in self.instances:
            o += u30(name) + u30(sup) + bytes([self.SEALED]) + u30(0) + u30(iinit) + u30(0)
        for cinit, traits in self.classes:
            o += u30(cinit) + u30(len(traits))
            for mn, kind, slot, typ in traits:
                o += u30(mn) + bytes([kind]) + u30(slot) + u30(typ) + u30(0)
        o += u30(len(self.scripts))
        for init, name, index in self.scripts:
            o += u30(init) + u30(1) + u30(name) + bytes([self.TRAIT_CLASS]) + u30(0) + u30(index)
        o += u30(len(self.bodies))
        for m, stack, local, iscope, mscope, code in self.bodies:
            o += u30(m) + u30(stack) + u30(local) + u30(iscope) + u30(mscope) + u30(len(code)) + code
            o += u30(0) + u30(0)                                     # no exceptions, no traits
        return bytes(o)


SPRITE_CHAIN = ['Object', 'flash.events.EventDispatcher', 'flash.display.DisplayObject',
                'flash.display.InteractiveObject', 'flash.display.DisplayObjectContainer',
                'flash.display.Sprite']


def scripts(numbers):
    a = Abc()
    # Classes before their subclasses (each script runs when first needed; order kept anyway).
    a.define('mx.core.SpriteAsset', SPRITE_CHAIN)
    for n in numbers:
        a.define(f'{PKG}.Main_Button_{n}', SPRITE_CHAIN + ['mx.core.SpriteAsset'])
    a.define(f'{PKG}.Main', SPRITE_CHAIN,
             statics=[(f'Button_{n}', f'{PKG}.Main_Button_{n}') for n in GAME_ICONS])
    return a.bytes()


# --- The movie ---------------------------------------------------------------------------------

def movie(pics):
    body = bytearray()
    body += exporter_info('input_icons')
    body += tag(69, struct.pack('<I', 0x09))                         # FileAttributes: AS3, network
    body += tag(9, bytes(3))                                         # background black
    body += tag(43, cstr(f'{PKG.replace(".", "_")}_Main'))           # frame label
    links, cid = [], 1
    for n, img, _ in pics:
        body += bitmap(cid, img) + shape(cid + 1, cid, img) + sprite(cid + 2, cid + 1)
        links.append((cid + 2, f'{PKG}.Main_Button_{n}'))
        cid += 3
    body += tag(56, struct.pack('<H', len(links)) + b''.join(struct.pack('<H', c) + cstr(s) for c, s in links))
    body += tag(82, struct.pack('<I', 1) + cstr('frame1') + scripts([n for n, _, _ in pics]))
    sym = links + [(0, f'{PKG}.Main')]
    body += tag(76, struct.pack('<H', len(sym)) + b''.join(struct.pack('<H', c) + cstr(s) for c, s in sym))
    body += tag(1, b'') + tag(0, b'')
    head = rect(0, 1920 * 20, 0, 1080 * 20) + struct.pack('<HH', 30 << 8, 1)   # stage, 30 fps, 1 frame
    data = bytearray(b'GFX' + bytes([42]) + b'\0\0\0\0') + head + body
    struct.pack_into('<I', data, 4, len(data))
    return bytes(data)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--keycaps', dest='glyphs', default=os.path.join(HERE, 'assets', 'keycaps'))
    ap.add_argument('--kenney', dest='pack', default=os.path.join(HERE, 'assets', 'kenney'))
    ap.add_argument('--out', default=os.path.join(HERE, 'out'))
    a = ap.parse_args()
    pics = pictures(a.glyphs, a.pack)
    data = movie(pics)
    os.makedirs(a.out, exist_ok=True)
    path = os.path.join(a.out, 'input_icons_truekeys.gfx')
    open(path + '.tmp', 'wb').write(data)
    os.replace(path + '.tmp', path)
    with open(os.path.join(a.out, 'input_icons_truekeys.txt'), 'w') as f:
        for n, _, src in pics:
            f.write(f'Main_Button_{n}\t{src}\n')
    sheet = Image.new('RGBA', (16 * 68, ((len(pics) + 15) // 16) * 68), (60, 62, 70, 255))
    for i, (_, img, _) in enumerate(pics):
        sheet.alpha_composite(img, ((i % 16) * 68 + 2, (i // 16) * 68 + 2))
    sheet.save(os.path.join(a.out, 'input_icons_truekeys.png'))
    print(f'{path}: {len(data)} bytes, {len(pics)} icon classes ({len(PAD)} pad, {len(STICKS)} stick, '
          f'{len(pics) - len(PAD) - len(STICKS) - len(EXTRA)} keycaps, {len(EXTRA)} extra)')


if __name__ == '__main__':
    main()
