#!/usr/bin/env python3
"""Generate vectors.lua: 64-bit and 32-bit test vectors from Python's bigints.
Deterministic (fixed seed). Run: python3 gen_vectors.py > vectors.lua"""
import random

random.seed(20260101)
M64, M32 = (1 << 64) - 1, (1 << 32) - 1
EDGE = [0, 1, 2, 3, 10, 0xFFFF, 0x10000, M32 - 1, M32, 1 << 32, (1 << 32) + 1,
        (1 << 53) - 1, 1 << 53, (1 << 63) - 1, 1 << 63, (1 << 63) + 1, M64 - 1, M64]

def s64(x): return x - (1 << 64) if x >> 63 else x
def u64(x): return x & M64
def lh(x): return x & M32, x >> 32
def tdiv(a, b):
    q = abs(a) // abs(b)
    return q if (a < 0) == (b < 0) else -q
def trem(a, b): return a - tdiv(a, b) * b

def rnd64():
    k = random.choice([8, 16, 32, 40, 53, 63, 64])
    return random.getrandbits(k)

vals = EDGE + [rnd64() for _ in range(60)]
pairs = [(a, b) for a in EDGE for b in EDGE] + [(rnd64(), rnd64()) for _ in range(400)]

def f(x): return f"{x}.0"
def row(op, a, b, r):
    al, ah = lh(a); bl, bh = lh(b)
    out = [f"op=\"{op}\"", f"al={f(al)}", f"ah={f(ah)}", f"bl={f(bl)}", f"bh={f(bh)}"]
    if isinstance(r, tuple):
        out += [f"rl={f(r[0])}", f"rh={f(r[1])}"]
    else:
        out.append(f"r={r}")
    return "{" + ",".join(out) + "},"

print("return {")
for a, b in pairs:
    print(row("add", a, b, lh(u64(a + b))))
    print(row("sub", a, b, lh(u64(a - b))))
    print(row("mul", a, b, lh(u64(a * b))))
    print(row("and", a, b, lh(a & b)))
    print(row("or", a, b, lh(a | b)))
    print(row("xor", a, b, lh(a ^ b)))
    print(row("ult", a, b, "true" if a < b else "false"))
    print(row("slt", a, b, "true" if s64(a) < s64(b) else "false"))
    if b != 0:
        print(row("udiv", a, b, lh(a // b)))
        print(row("urem", a, b, lh(a % b)))
        if not (s64(a) == -(1 << 63) and s64(b) == -1):
            print(row("sdiv", a, b, lh(u64(tdiv(s64(a), s64(b))))))
            print(row("srem", a, b, lh(u64(trem(s64(a), s64(b))))))
for a in vals:
    for n in [0, 1, 2, 7, 16, 31, 32, 33, 40, 63]:
        al, ah = lh(a)
        for op, r in (("shl", u64(a << n)), ("shr", a >> n), ("sar", u64(s64(a) >> n))):
            print("{" + f'op="{op}",al={f(al)},ah={f(ah)},n={n},rl={f(lh(r)[0])},rh={f(lh(r)[1])}' + "},")
    al, ah = lh(a)
    print("{" + f'op="neg",al={f(al)},ah={f(ah)},rl={f(lh(u64(-a))[0])},rh={f(lh(u64(-a))[1])}' + "},")
    print("{" + f'op="utostr",al={f(al)},ah={f(ah)},s="{a}"' + "},")
    print("{" + f'op="itostr",al={f(al)},ah={f(ah)},s="{s64(a)}"' + "},")
# 32-bit multiply (low 32 bits) and full product.
M32S = [0, 1, 2, 65535, 65536, 65537, (1 << 31) - 1, 1 << 31, M32 - 1, M32, 123456789, 987654321]
for _ in range(100): M32S.append(random.getrandbits(32))
for a in M32S:
    for b in M32S[:30] + [random.getrandbits(32) for _ in range(10)]:
        p = a * b
        print("{" + f'op="mul32",al={f(a)},bl={f(b)},rl={f(p & M32)},rh={f(p >> 32)}' + "},")
print("}")
