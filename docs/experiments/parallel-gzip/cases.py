"""cases.py CORPUS OUT: gzip files that a decoder must get right, and ones it
must refuse, made from the large sample of the benchmark corpus. Writes
OUT/cases.tsv: name, whether it should decode, bytes and CRC-32 expected."""
import gzip, os, random, sys, tarfile, zlib

corpus, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)
rng = random.Random(6)

with tarfile.open(os.path.join(corpus, "large", "tar-gz.tar.gz")) as tar:
    text = tar.extractfile(tar.getmembers()[0]).read()
text = text[: 64 << 20]
noise = rng.randbytes(16 << 20)
rows = []


def put(name, data, plain):
    with open(os.path.join(out, name), "wb") as f:
        f.write(data)
    if plain is None:
        rows.append((name, "refuse", 0, 0))
    else:
        rows.append((name, "decode", len(plain), zlib.crc32(plain)))


def member(data, level=6, **kw):
    return gzip.compress(data, level, mtime=0, **kw)


def flushed(data, every):
    """One member with a full flush now and then, as pigz --independent does."""
    c = zlib.compressobj(6, zlib.DEFLATED, 31)
    parts = []
    for i in range(0, len(data), every):
        parts.append(c.compress(data[i : i + every]))
        parts.append(c.flush(zlib.Z_FULL_FLUSH))
    parts.append(c.flush())
    return b"".join(parts)


good = member(text)
put("text.gz", good, text)
put("text-fast.gz", member(text, 1), text)
put("text-best.gz", member(text, 9), text)
put("flushed.gz", flushed(text, 1 << 20), text)
put("noise.gz", member(noise), noise)
put("stored.gz", member(text[: 16 << 20], 0), text[: 16 << 20])
mixed = text[: 8 << 20] + noise[: 8 << 20] + b"\0" * (32 << 20) + text[: 8 << 20]
put("mixed.gz", member(mixed), mixed)
put("zeros.gz", member(b"\0" * (256 << 20)), b"\0" * (256 << 20))
put("empty.gz", member(b""), b"")
put("small.gz", member(b"small"), b"small")
many = [text[i : i + (1 << 20)] for i in range(0, 24 << 20, 1 << 20)]
put("members.gz", b"".join(member(m) for m in many), b"".join(many))
put("members-two.gz", good + member(noise), text + noise)
put("member-empty-between.gz", good + member(b"") + member(b"end"), text + b"end")
# What tka does with these is in crates/core/src/formats/gzip.rs.
put("zero-padding.gz", good + b"\0" * 4096, text)
put("garbage-after.gz", good + b"not a gzip member", text)

n = len(good)
put("cut-header.gz", good[:7], None)
for name, at in (("cut-early", 100), ("cut-middle", n // 2), ("cut-trailer", n - 4), ("cut-last", n - 1)):
    put(name + ".gz", good[:at], None)
for name, at in (("flip-early", 1000), ("flip-middle", n // 2), ("flip-late", n - 100)):
    bad = bytearray(good)
    bad[at] ^= 0x10
    put(name + ".gz", bytes(bad), None)
bad = bytearray(good)
bad[-8] ^= 1
put("wrong-crc.gz", bytes(bad), None)
bad = bytearray(good)
bad[-4] ^= 1
put("wrong-size.gz", bytes(bad), None)
put("second-member-cut.gz", good + member(noise)[:-100], None)
bad = bytearray(member(noise))
bad[-8] ^= 1
put("second-member-wrong-crc.gz", good + bytes(bad), None)

with open(os.path.join(out, "cases.tsv"), "w", newline="\n") as f:
    for row in rows:
        f.write("\t".join(map(str, row)) + "\n")
print(len(rows), "cases")
