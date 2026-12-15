#!/usr/bin/env python3
"""Builds the trigger pressure meter's UI movie and its letter shapes.

- `assets/meter/truekeys_meter.gfx`: a Scaleform movie (GFX, AS3) the runtime shows on the game's
  own UI. Its root class `truekeys.Meter` (a MovieClip) has one method, `tk_draw(spec)`, which
  clears the root's graphics and fills the polygons in `spec`: one per line,
  `colour,alpha,M,x,y,x,y,...,M,x,y,...` (colour 0xRRGGBB as a decimal number, alpha 0-1, `M` starts a
  new contour; contours of one line are filled together, even-odd, so letters keep their holes).
  Coordinates are stage pixels of a 1920 x 1080 stage. An empty spec clears it. All the layout is
  in the runtime (crates/controls/src/meter.rs); the movie only draws.
- `crates/controls/src/meter_font.rs`: the letters the meter writes with, as flattened outlines
  in font units (1000 per em), from DejaVu Sans Bold (see THIRD-PARTY.md).

Usage: tools/build_meter_movie.py [--font /usr/share/fonts/TTF/DejaVuSans-Bold.ttf]
"""

import argparse, os, struct, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from build_icon_library import HERE, exporter_info, rect, tag, cstr, u30   # noqa: E402

CHARS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789%+/-'
CLASS = 'truekeys.Meter'
METHOD = 'tk_draw'
MOVIE_CHAIN = ['Object', 'flash.events.EventDispatcher', 'flash.display.DisplayObject',
               'flash.display.InteractiveObject', 'flash.display.DisplayObjectContainer',
               'flash.display.Sprite', 'flash.display.MovieClip']


# --- AVM2 -------------------------------------------------------------------------------------

class Asm:
    """Bytecode with forward / backward labels (branch offsets are s24 from the next instruction)."""

    def __init__(self):
        self.code, self.labels, self.fix = bytearray(), {}, []

    def op(self, *b):
        self.code += bytes(b)
        return self

    def u(self, v):
        self.code += u30(v)
        return self

    def label(self, name, mark=False):
        self.labels[name] = len(self.code)
        if mark:
            self.code.append(0x09)        # label: a backward branch's target (it lands on it)
        return self

    def br(self, opcode, name):
        self.code.append(opcode)
        self.fix.append((len(self.code), name))
        self.code += b'\0\0\0'
        return self

    def done(self):
        for at, name in self.fix:
            off = self.labels[name] - (at + 3)
            self.code[at:at + 3] = struct.pack('<i', off)[:3]
        return bytes(self.code)


class Abc:
    PACKAGE, QNAME, MULTINAME_L = 0x16, 0x07, 0x1B

    def __init__(self):
        self.strings, self.namespaces, self.ns_sets, self.multinames = [], [], [], []
        self.methods, self.bodies = [], []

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

    def _mn(self, e):
        if e not in self.multinames:
            self.multinames.append(e)
        return self.multinames.index(e) + 1

    def qname(self, full):
        pkg, _, name = full.rpartition('.')
        return self._mn((self.QNAME, self.ns(pkg), self.string(name)))

    def index_name(self):
        """A runtime name in the public namespace (`a[i]`)."""
        s = (self.ns(''),)
        if s not in self.ns_sets:
            self.ns_sets.append(s)
        return self._mn((self.MULTINAME_L, self.ns_sets.index(s) + 1))

    def method(self, code, params, max_stack, locals_, init_scope, max_scope):
        m = len(self.methods)
        self.methods.append(params)
        self.bodies.append((m, max_stack, locals_, init_scope, max_scope, code))
        return m

    def bytes(self, name, sup, iinit, cinit, methods, script):
        o = bytearray(struct.pack('<HH', 16, 46))
        o += u30(0) + u30(0) + u30(0)
        o += u30(len(self.strings) + 1)
        for s in self.strings:
            o += u30(len(s)) + s
        o += u30(len(self.namespaces) + 1)
        for k, s in self.namespaces:
            o += bytes([k]) + u30(s)
        o += u30(len(self.ns_sets) + 1)
        for s in self.ns_sets:
            o += u30(len(s)) + b''.join(u30(n) for n in s)
        o += u30(len(self.multinames) + 1)
        for e in self.multinames:
            o += bytes([e[0]]) + b''.join(u30(v) for v in e[1:])
        o += u30(len(self.methods))
        for params in self.methods:
            o += u30(params) + u30(0) + b''.join(u30(0) for _ in range(params)) + u30(0) + bytes([0])
        o += u30(0)                                          # no metadata
        o += u30(1)                                          # one class
        o += u30(name) + u30(sup) + bytes([0]) + u30(0) + u30(iinit)   # dynamic, not sealed
        o += u30(len(methods))
        for i, (mn, m) in enumerate(methods, 1):
            o += u30(mn) + bytes([1]) + u30(i) + u30(m)     # trait Method
        o += u30(cinit) + u30(0)
        o += u30(1) + u30(script) + u30(1) + u30(name) + bytes([4]) + u30(1) + u30(0)   # trait Class
        o += u30(len(self.bodies))
        for m, stack, locals_, iscope, mscope, code in self.bodies:
            o += u30(m) + u30(stack) + u30(locals_) + u30(iscope) + u30(mscope) + u30(len(code)) + code
            o += u30(0) + u30(0)
        return bytes(o)


def scripts():
    a = Abc()
    d = len(MOVIE_CHAIN)
    name, sup = a.qname(CLASS), a.qname(MOVIE_CHAIN[-1])
    pub = lambda n: a.qname(n)          # public names: `.n` has an empty package
    graphics, clear, split, length = pub('graphics'), pub('clear'), pub('split'), pub('length')
    begin, move, line, end = pub('beginFill'), pub('moveTo'), pub('lineTo'), pub('endFill')
    at = a.index_name()
    nl, comma, m_ = a.string('\n'), a.string(','), a.string('M')

    # tk_draw(s): locals 1 s, 2 g, 3 lines, 4 i, 5 p, 6 j
    c = Asm()
    c.op(0xD0, 0x30)                                                    # this; pushscope
    c.op(0xD0, 0x66).u(graphics).op(0xD6)                               # g = this.graphics
    c.op(0xD2, 0x4F).u(clear).u(0)                                      # g.clear()
    c.op(0xD1, 0x2C).u(nl).op(0x46).u(split).u(1).op(0xD7)              # lines = s.split("\n")
    c.op(0x24, 0, 0x63).u(4)                                            # i = 0
    c.br(0x10, 'cond_i')
    c.label('body_i', mark=True)
    c.op(0xD3, 0x62).u(4).op(0x66).u(at)                                # lines[i]
    c.op(0x2C).u(comma).op(0x46).u(split).u(1).op(0x63).u(5)            # p = lines[i].split(",")
    c.op(0x62).u(5).op(0x66).u(length).op(0x24, 4).br(0x15, 'next_i')   # if (p.length < 4) next
    c.op(0xD2)                                                          # g.beginFill(p[0], p[1])
    c.op(0x62).u(5).op(0x24, 0, 0x66).u(at).op(0x75)
    c.op(0x62).u(5).op(0x24, 1, 0x66).u(at).op(0x75)
    c.op(0x4F).u(begin).u(2)
    c.op(0x24, 2, 0x63).u(6)                                            # j = 2
    c.br(0x10, 'cond_j')
    c.label('body_j', mark=True)
    c.op(0x62).u(5).op(0x62).u(6).op(0x66).u(at)                        # if (p[j] != "M") line
    c.op(0x2C).u(m_).br(0x14, 'line')
    c.op(0xD2)                                                          # g.moveTo(p[j+1], p[j+2])
    c.op(0x62).u(5).op(0x62).u(6).op(0x24, 1, 0xC5, 0x66).u(at).op(0x75)
    c.op(0x62).u(5).op(0x62).u(6).op(0x24, 2, 0xC5, 0x66).u(at).op(0x75)
    c.op(0x4F).u(move).u(2)
    c.op(0x62).u(6).op(0x24, 3, 0xC5, 0x63).u(6)                        # j += 3
    c.br(0x10, 'cond_j')
    c.label('line')
    c.op(0xD2)                                                          # g.lineTo(p[j], p[j+1])
    c.op(0x62).u(5).op(0x62).u(6).op(0x66).u(at).op(0x75)
    c.op(0x62).u(5).op(0x62).u(6).op(0x24, 1, 0xC5, 0x66).u(at).op(0x75)
    c.op(0x4F).u(line).u(2)
    c.op(0x62).u(6).op(0x24, 2, 0xC5, 0x63).u(6)                        # j += 2
    c.label('cond_j')
    c.op(0x62).u(6).op(0x24, 1, 0xC5)                                   # while (j + 1 < p.length)
    c.op(0x62).u(5).op(0x66).u(length).br(0x15, 'body_j')
    c.op(0xD2, 0x4F).u(end).u(0)                                        # g.endFill()
    c.label('next_i')
    c.op(0x62).u(4).op(0xC0, 0x63).u(4)                                 # i++
    c.label('cond_i')
    c.op(0x62).u(4).op(0xD3, 0x66).u(length).br(0x15, 'body_i')         # while (i < lines.length)
    c.op(0x47)
    draw = a.method(c.done(), 1, 8, 7, d + 3, d + 4)

    iinit = a.method(bytes([0xD0, 0x30, 0xD0, 0x49, 0x00, 0x47]), 0, 1, 1, d + 3, d + 4)   # super()
    cinit = a.method(bytes([0xD0, 0x30, 0x47]), 0, 1, 1, d + 2, d + 3)
    s = bytearray([0xD0, 0x30, 0x65, 0x00])                             # global object
    for cl in MOVIE_CHAIN:
        s += bytes([0x60]) + u30(a.qname(cl)) + bytes([0x30])          # getlex, pushscope
    s += bytes([0x60]) + u30(sup) + bytes([0x58]) + u30(0)              # getlex super, newclass 0
    s += bytes([0x1D]) * d                                              # popscope
    s += bytes([0x68]) + u30(name) + bytes([0x47])                      # initproperty, return
    script = a.method(bytes(s), 0, 2, 1, 1, d + 2)
    return a.bytes(name, sup, iinit, cinit, [(a.qname(METHOD), draw)], script)


def movie():
    body = bytearray()
    body += exporter_info('truekeys_meter')
    body += tag(69, struct.pack('<I', 0x08))                           # FileAttributes: AS3
    body += tag(86, u30(1) + u30(0) + cstr('Scene1') + u30(0))          # one scene, no frame labels
    body += tag(82, struct.pack('<I', 1) + cstr('truekeys_meter') + scripts())
    body += tag(76, struct.pack('<H', 1) + struct.pack('<H', 0) + cstr(CLASS))   # root class
    body += tag(1, b'') + tag(0, b'')
    head = rect(0, 1920 * 20, 0, 1080 * 20) + struct.pack('<HH', 30 << 8, 1)
    data = bytearray(b'GFX' + bytes([10]) + b'\0\0\0\0') + head + body
    struct.pack_into('<I', data, 4, len(data))
    return bytes(data)


# --- Letters ----------------------------------------------------------------------------------

class Font:
    """Just enough TrueType: cmap format 4, loca / glyf simple glyphs, hmtx advances."""

    def __init__(self, path):
        d = self.d = open(path, 'rb').read()
        n = struct.unpack_from('>H', d, 4)[0]
        self.t = {d[12 + 16 * i:16 + 16 * i].decode(): struct.unpack_from('>I', d, 20 + 16 * i)[0] for i in range(n)}
        self.em = struct.unpack_from('>H', d, self.t['head'] + 18)[0]
        self.long_loca = struct.unpack_from('>h', d, self.t['head'] + 50)[0] == 1
        self.n_hmetrics = struct.unpack_from('>H', d, self.t['hhea'] + 34)[0]
        self.cmap = self._cmap()

    def _cmap(self):
        d, base = self.d, self.t['cmap']
        for i in range(struct.unpack_from('>H', d, base + 2)[0]):
            pid, eid, off = struct.unpack_from('>HHI', d, base + 4 + 8 * i)
            if pid == 3 and eid == 1 and struct.unpack_from('>H', d, base + off)[0] == 4:
                s = base + off
                segs = struct.unpack_from('>H', d, s + 6)[0] // 2
                ends = struct.unpack_from(f'>{segs}H', d, s + 14)
                starts = struct.unpack_from(f'>{segs}H', d, s + 16 + 2 * segs)
                deltas = struct.unpack_from(f'>{segs}h', d, s + 16 + 4 * segs)
                ro_at = s + 16 + 6 * segs
                ranges = struct.unpack_from(f'>{segs}H', d, ro_at)
                out = {}
                for k in range(segs):
                    for ch in range(starts[k], ends[k] + 1):
                        if ranges[k] == 0:
                            g = (ch + deltas[k]) & 0xFFFF
                        else:
                            g = struct.unpack_from('>H', d, ro_at + 2 * k + ranges[k] + 2 * (ch - starts[k]))[0]
                            g = (g + deltas[k]) & 0xFFFF if g else 0
                        out[ch] = g
                return out
        raise SystemExit('no Unicode cmap')

    def advance(self, g):
        i = min(g, self.n_hmetrics - 1)
        return struct.unpack_from('>H', self.d, self.t['hmtx'] + 4 * i)[0]

    def contours(self, g):
        d = self.d
        if self.long_loca:
            a, b = struct.unpack_from('>II', d, self.t['loca'] + 4 * g)
        else:
            a, b = (2 * v for v in struct.unpack_from('>HH', d, self.t['loca'] + 2 * g))
        if a == b:
            return []
        p = self.t['glyf'] + a
        nc = struct.unpack_from('>h', d, p)[0]
        if nc < 0:
            raise SystemExit(f'glyph {g} is composite: not supported')
        ends = struct.unpack_from(f'>{nc}H', d, p + 10)
        n = ends[-1] + 1
        q = p + 10 + 2 * nc
        q += 2 + struct.unpack_from('>H', d, q)[0]
        flags = []
        while len(flags) < n:
            f = d[q]; q += 1
            flags.append(f)
            if f & 8:
                flags += [f] * d[q]; q += 1
        def coords(short, same):
            nonlocal q
            v, out = 0, []
            for f in flags:
                if f & short:
                    dv = d[q]; q += 1
                    v += dv if f & same else -dv
                elif not f & same:
                    v += struct.unpack_from('>h', d, q)[0]; q += 2
                out.append(v)
            return out
        xs, ys = coords(2, 16), coords(4, 32)
        out, s = [], 0
        for e in ends:
            out.append([(xs[i], ys[i], flags[i] & 1) for i in range(s, e + 1)])
            s = e + 1
        return out


def flatten(contour, steps=4):
    """A TrueType contour (on / off curve points) as a polygon."""
    pts = contour
    if not pts:
        return []
    # Start on an on-curve point (or the midpoint of two off-curve ones).
    k = next((i for i, p in enumerate(pts) if p[2]), None)
    if k is None:
        a, b = pts[0], pts[1]
        pts = [((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, 1)] + pts[1:] + pts[:1]
    else:
        pts = pts[k:] + pts[:k]
    out = [(pts[0][0], pts[0][1])]
    cur, i, n = (pts[0][0], pts[0][1]), 1, len(pts)
    while i <= n:
        p = pts[i % n]
        if p[2]:
            cur = (p[0], p[1]); out.append(cur); i += 1
            continue
        nxt = pts[(i + 1) % n]
        end = (nxt[0], nxt[1]) if nxt[2] else ((p[0] + nxt[0]) / 2, (p[1] + nxt[1]) / 2)
        for t in range(1, steps + 1):
            t /= steps
            x = (1 - t) ** 2 * cur[0] + 2 * (1 - t) * t * p[0] + t * t * end[0]
            y = (1 - t) ** 2 * cur[1] + 2 * (1 - t) * t * p[1] + t * t * end[1]
            out.append((x, y))
        cur = end
        i += 2 if nxt[2] else 1
    if out[-1] == out[0]:
        out.pop()
    return out


def font_rs(path):
    f = Font(path)
    k = 1000 / f.em
    lines = ['//! Generated by tools/build_meter_movie.py from DejaVu Sans Bold (see THIRD-PARTY.md):',
             '//! the meter\'s letters as polygons in font units (1000 per em, y up from the baseline).',
             '//! Do not edit; rebuild instead.', '',
             '/// (character, advance, contours of (x, y) points)',
             'pub static GLYPHS: &[(char, i16, &[&[(i16, i16)]])] = &[']
    for ch in CHARS:
        g = f.cmap[ord(ch)]
        cs = [flatten(c) for c in f.contours(g)]
        body = ', '.join('&[' + ', '.join(f'({round(x * k)}, {round(y * k)})' for x, y in c) + ']' for c in cs if len(c) >= 3)
        lines.append(f"    ({ch!r}, {round(f.advance(g) * k)}, &[{body}]),")
    lines.append('];')
    return '\n'.join(lines) + '\n'


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--font', default='/usr/share/fonts/TTF/DejaVuSans-Bold.ttf')
    a = ap.parse_args()
    out = os.path.join(HERE, 'assets', 'meter')
    os.makedirs(out, exist_ok=True)
    data = movie()
    open(os.path.join(out, 'truekeys_meter.gfx'), 'wb').write(data)
    rs = os.path.join(HERE, 'crates', 'controls', 'src', 'meter_font.rs')
    open(rs, 'w').write(font_rs(a.font))
    print(f'truekeys_meter.gfx: {len(data)} bytes; meter_font.rs: {len(CHARS)} letters')


if __name__ == '__main__':
    main()
