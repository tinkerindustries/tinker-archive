"""speed.py GZ_EVAL FILE...: each decoder in turn, the order reversed every other
round, with the median time, its ratio to zlib-rs round by round, and the peak."""
import os, re, statistics as s, subprocess, sys

exe = sys.argv[1]
variants = [("zlib-rs", 1)] + [("rapidgzip-core", n) for n in (4, 8, 16)]
env = dict(os.environ, NOCRC="1")
for path in sys.argv[2:]:
    got = {v: [] for v in variants}
    peak = {v: 0 for v in variants}
    for i in range(7):
        for v in variants if i % 2 == 0 else variants[::-1]:
            command = [exe, v[0], str(v[1]), path]
            out = subprocess.run(command, capture_output=True, text=True, env=env, check=True).stdout
            m = re.search(r" ([\d.]+) s (\d+) bytes .* peak (\d+) MB ok", out)
            got[v].append(float(m[1]))
            peak[v] = max(peak[v], int(m[3]))
            size = int(m[2])
    print(f"{os.path.basename(path)}: {os.path.getsize(path) / 1e6:.0f} MB packed, {size / 1e6:.0f} MB out")
    for v in variants:
        paired = s.median(a / b for a, b in zip(got[v], got[variants[0]]))
        print(f"  {v[0]:14} {v[1]:2}  {s.median(got[v]):.3f} s  {paired:.2f}  peak {peak[v]} MB")
