"""inputs.py OUT SOURCES PROGRAMS: makes the gzip files of the table that are not
in the benchmark corpus. SOURCES is a folder of source code (the table's was
600 MiB of Cargo's registry), PROGRAMS one of compiled programs."""
import os, random, sys, tarfile, zlib

out, sources, programs = sys.argv[1:]
os.makedirs(out, exist_ok=True)


def gzip_of(name, pieces):
    c = zlib.compressobj(6, zlib.DEFLATED, 31)
    total = 0
    with open(os.path.join(out, name), "wb") as f:
        for piece in pieces:
            total += len(piece)
            f.write(c.compress(piece))
        f.write(c.flush())
    print(name, f"{total / os.path.getsize(os.path.join(out, name)):.1f} to 1")


def tar_of(name, folder, limit):
    total = 0
    with tarfile.open(os.path.join(out, name), "w:gz", compresslevel=6) as tar:
        for root, folders, files in os.walk(folder):
            folders.sort()
            for file in sorted(files):
                path = os.path.join(root, file)
                try:
                    total += os.path.getsize(path)
                    tar.add(path, arcname=os.path.relpath(path, folder), recursive=False)
                except OSError:
                    continue
            if total > limit:
                break


def logs(rng):
    hosts = [f"10.0.{rng.randrange(8)}.{rng.randrange(250)}" for _ in range(40)]
    paths = ["/api/v1/items", "/api/v1/users", "/static/app.js", "/health", "/login"]
    total, t = 0, 1700000000
    while total < (1 << 30):
        lines = []
        for _ in range(4096):
            t += rng.random() < 0.2
            lines.append(
                f'{rng.choice(hosts)} - - [{t}] "GET {rng.choice(paths)}?id={rng.randrange(100000)} HTTP/1.1" '
                f'200 {rng.randrange(100, 9999)} "-" "Mozilla/5.0 (X11; Linux x86_64)"\n'
            )
        piece = "".join(lines).encode()
        total += len(piece)
        yield piece


def runs(rng, every):
    """1 KiB of noise, then zeros, `every` KiB at a time, 1 GiB in all."""
    for _ in range((1 << 30) // (every << 10)):
        yield rng.randbytes(1024) + b"\0" * ((every - 1) << 10)


tar_of("src.tar.gz", sources, 600 << 20)
tar_of("bin.tar.gz", programs, 1 << 40)
gzip_of("logs.gz", logs(random.Random(9)))
rng = random.Random(8)
for every in (4, 16, 64, 256):
    gzip_of(f"ratio-{every}.gz", runs(rng, every))
gzip_of("zeros-8g.gz", (b"\0" * (1 << 20) for _ in range(8 << 10)))
