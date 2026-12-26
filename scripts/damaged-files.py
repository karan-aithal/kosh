#!/usr/bin/env python3
"""Makes damaged and hostile files of every kind the preview knows.
Usage: TMPDIR=folder damaged-files.py FOLDER PART PARTS, for example out 0 1 for all of them in one folder.
The same files every time. The names begin with their place in the list. Needs Pillow, ffmpeg, 7z and zstd.
Three are 5 GB large but take no room; copy them only with cp --sparse=always."""
import gzip, io, json, lzma, os, random, socket, struct, subprocess, sys, tarfile, zipfile, zlib
from PIL import Image

out, part, parts = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
os.makedirs(out, exist_ok=True); os.chdir(out)
tmp = os.environ["TMPDIR"]

def picture(kind, **k):
    im = Image.effect_noise((160, 120), 60).convert("RGB"); b = io.BytesIO(); im.save(b, kind, **k); return b.getvalue()
def zipped(files):
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w", zipfile.ZIP_DEFLATED) as z:
        for n, d in files.items(): z.writestr(n, d)
    return b.getvalue()
def tarred(mode):
    b = io.BytesIO()
    with tarfile.open(fileobj=b, mode=mode) as t:
        for i in range(12):
            d = b"words and more words %d\n" % i * 50; h = tarfile.TarInfo("dir/file %d.txt" % i); h.size = len(d); t.addfile(h, io.BytesIO(d))
    return b.getvalue()
def av(name, *args):
    p = os.path.join(tmp, "base%d-" % part + name)
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", *args, p], check=True); d = open(p, "rb").read(); os.remove(p); return d
V = ["-f", "lavfi", "-i", "testsrc=s=160x120:d=2:r=10"]; A = ["-f", "lavfi", "-i", "sine=d=2"]
def pdf():
    objs = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R 6 0 R]/Count 2>>",
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>", None,
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>"]
    s = zlib.compress(b"BT /F 20 Tf 20 100 Td (Hello pages) Tj ET 1 0 0 rg 10 10 50 50 re f"); objs[3] = b"<</Length %d/Filter/FlateDecode>>stream\n" % len(s) + s + b"\nendstream"
    b, at = b"%PDF-1.5\n", []
    for i, o in enumerate(objs): at.append(len(b)); b += b"%d 0 obj\n" % (i + 1) + o + b"\nendobj\n"
    x = len(b); b += b"xref\n0 7\n0000000000 65535 f \n" + b"".join(b"%010d 00000 n \n" % a for a in at)
    return b + b"trailer<</Size 7/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % x
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
docs = {
 "docx": {"[Content_Types].xml": "<Types/>", "word/document.xml": f"<w:document {W}><w:body>" + "<w:p><w:r><w:t>Hello words</w:t></w:r></w:p>" * 40 + "</w:body></w:document>"},
 "xlsx": {"[Content_Types].xml": "<Types/>", "xl/workbook.xml": "<workbook/>", "xl/sharedStrings.xml": "<sst>" + "<si><t>cell</t></si>" * 40 + "</sst>", "xl/worksheets/sheet1.xml": "<worksheet><sheetData><row><c t='s'><v>1</v></c></row></sheetData></worksheet>"},
 "pptx": {"[Content_Types].xml": "<Types/>", "ppt/slides/slide1.xml": "<p:sld xmlns:p='p' xmlns:a='a'>" + "<a:p><a:r><a:t>slide</a:t></a:r></a:p>" * 40 + "</p:sld>"},
}
for k in ("odt", "ods", "odp"):
    docs[k] = {"mimetype": "application/vnd.oasis.opendocument.text", "content.xml": "<office:document-content xmlns:office='o' xmlns:text='t'><office:body>" + "<text:p>Hello words</text:p>" * 40 + "</office:body></office:document-content>"}
svg = b'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><defs><linearGradient id="g"><stop offset="0" stop-color="red"/><stop offset="1"/></linearGradient></defs><rect width="90" height="50" fill="url(#g)"/><path d="M0 0L50 50Q90 0 120 80Z"/><text x="9" y="80">Hi</text></svg>'
code = b"".join(b"/// Text\nfn f%d(a: &str) -> u32 { let s = \"x\\n\"; /* c */ a.len() as u32 + %d }\n" % (i, i) for i in range(300))
random.seed(1); import numpy; numpy.random.seed(1)
base = {k: (lambda k=k, f=f: picture(f)) for k, f in dict(png="PNG", jpg="JPEG", webp="WEBP", gif="GIF", bmp="BMP", tiff="TIFF", ico="ICO", ppm="PPM").items()}
base |= {"svg": lambda: svg, "pdf": pdf, "rs": lambda: code, "json": lambda: json.dumps({"a": [1, {"b": "c"}] * 200}).encode(), "txt": lambda: "Grüße, 漢字 and words\n".encode() * 300,
 "zip": lambda: zipped({"d/f%d.txt" % i: "words " * 99 for i in range(20)}), "tar": lambda: tarred("w"), "tar.gz": lambda: tarred("w:gz"), "tar.bz2": lambda: tarred("w:bz2"), "tar.xz": lambda: tarred("w:xz")}
base["tar.zst"] = lambda: subprocess.run(["zstd", "-c"], input=tarred("w"), capture_output=True, check=True).stdout
def seven():
    p = os.path.join(tmp, "b%d.7z" % part); subprocess.run(["7z", "a", "-si" + "a.txt", p], input=b"words " * 999, capture_output=True, check=True); d = open(p, "rb").read(); os.remove(p); return d
base["7z"] = seven
base |= {k: (lambda k=k: zipped(docs[k])) for k in docs}
base |= {"mp4": lambda: av("a.mp4", *V, *A, "-pix_fmt", "yuv420p"), "mkv": lambda: av("a.mkv", *V, *A), "webm": lambda: av("a.webm", *V, "-c:v", "libvpx"), "avi": lambda: av("a.avi", *V), "mov": lambda: av("a.mov", *V),
 "mp3": lambda: av("a.mp3", *A, "-metadata", "title=x"), "flac": lambda: av("a.flac", *A), "ogg": lambda: av("a.ogg", *A, "-c:a", "libvorbis"), "opus": lambda: av("a.opus", *A), "m4a": lambda: av("a.m4a", *A), "wav": lambda: av("a.wav", *A)}

def damage(good, r):
    n = len(good)
    def noise(m, times):
        b = bytearray(good)
        for _ in range(times): b[r.randrange(min(m, n))] = r.randrange(256)
        return bytes(b)
    def run(m, what):
        b = bytearray(good); a = r.randrange(max(1, min(m, n) - 8)); b[a:a + len(what)] = what; return bytes(b)
    c = r.randrange(n)
    yield from [good, good[:n // 2], good[:r.randrange(1, 40)], good[:-7], noise(64, 4), noise(512, 12), noise(n, 5), noise(n, 60), run(256, b"\xff" * 8), run(1024, b"\xff\xff\xff\x7f"), run(n, bytes(400)),
        good[:c] + good[c // 2:], good[:16] + r.randbytes(4000)]

files = []
kinds = list(base)
for i, k in enumerate(kinds):
    def make(k=k, i=i):
        r = random.Random(k); good = base[k](); all = list(damage(good, r))
        if k in docs:
            for name in docs[k]:
                for d in list(damage(docs[k][name].encode(), r))[1:6]: all.append(zipped(docs[k] | {name: d}))
        all.append(base[kinds[(i + 7) % 14]]())  # says one kind and is another
        return [(f"{n}.{k}", d) for n, d in enumerate(all)]
    files.append(make)

def png(w, h, bits=8, colour=2, data=b""):
    c = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + c(b"IHDR", struct.pack(">IIBBBBB", w, h, bits, colour, 0, 0, 0)) + c(b"IDAT", data) + c(b"IEND", b"")
def odd():
    z = zlib.compressobj(9); bomb = b"".join(z.compress(bytes(1 << 20)) for _ in range(500)) + z.flush()
    laugh = '<?xml version="1.0"?><!DOCTYPE s [<!ENTITY a "aaaaaaaaaa">' + "".join(f'<!ENTITY {chr(98+i)} "{("&"+chr(97+i)+";")*10}">' for i in range(9)) + "]>"
    many = zipped({f"d{i%50}/{i}": "" for i in range(60000)})
    ways = zipped({"../../x": "a", "/etc/passwd": "b", "a\nb": "c", "\u202efdp.exe": "d", "<b>&amp;": "e", "x" * 5000: "f"})
    p = pdf()
    return [("size.png", png(0x7fffffff, 0x7fffffff)), ("none.png", png(0, 0)), ("bomb.png", png(60000, 60000, 1, 0, bomb)), ("bomb.svg", (laugh + '<svg xmlns="http://www.w3.org/2000/svg"><text>&j;</text></svg>').encode()),
     ("deep.svg", b'<svg xmlns="http://www.w3.org/2000/svg">' + b"<g>" * 200000), ("size.svg", svg.replace(b"0 0 200 100", b"0 0 1e30 1e-30")), ("out.svg", svg.replace(b"</svg>", b'<image href="file:///etc/passwd" width="9" height="9"/><image href="http://127.0.0.1:9/x" width="9" height="9"/></svg>')),
     ("filter.svg", svg.replace(b"<rect", b'<filter id="f"><feGaussianBlur stdDeviation="99999"/></filter><rect filter="url(#f)"')), ("deep.docx", zipped({"word/document.xml": f"<w:document {W}>" + "<w:p>" * 300000})), ("laugh.docx", zipped({"word/document.xml": laugh + "<a>&j;</a>"})),
     ("bomb.docx", zipped({"word/document.xml": f"<w:document {W}><w:t>" + "a " * 60000000})), ("loop.pdf", p.replace(b"[3 0 R 6 0 R]/Count 2", b"[2 0 R 2 0 R]/Count 9")), ("count.pdf", p.replace(b"/Count 2", b"/Count 999999999")), ("wide.pdf", p.replace(b"[0 0 300 200]", b"[0 0 9e9 1]  ")), ("tall.pdf", p.replace(b"[0 0 300 200]", b"[0 0 1 99999]")),
     ("many.zip", many), ("ways.zip", ways), ("bomb.tar.gz", gzip.compress(tarred("w")[:512] + bytes(300 << 20), 6)), ("bomb.tar.xz", lzma.compress(bytes(200 << 20), preset=0)), ("deep.json", b"[" * 900000), ("deep.rs", b"/*" * 450000), ("quotes.rs", b'"\\' * 450000), ("line.rs", b"fn a(){} " * 100000), ("line.txt", b"x" * 40_000_000),
     ("marks.txt", ("a" + "\u0301" * 200000).encode()), ("marks.rs", ("//" + "\u0301" * 400000).encode()), ("way.txt", "\u202e\u2066abc\u2069\u200b".encode() * 5000), ("wide.txt", "﷽".encode() * 100000), ("half.txt", b"\xff\xfe" + b"\x00\xd8" * 5000), ("nul.txt", bytes(100000)), ("ends.txt", b"\r\n\r\r\n" * 300000), ("bytes.txt", bytes(range(1, 256)) * 400), ("tabs.txt", b"\t" * 500000), ("one.txt", b"\xef\xbb\xbf"), ("empty.png", b""), ("empty.pdf", b""), ("empty.zip", b""), ("no-ending", random.Random(5).randbytes(9000))]
def strange():
    def sparse(n, head=b""):
        def f(p):
            with open(p, "wb") as h: h.write(head); h.truncate(n)
        return f
    big = 5 << 30
    return [("pipe.png", os.mkfifo), ("pipe.txt", os.mkfifo), ("plug.pdf", lambda p: socket.socket(socket.AF_UNIX).bind(p)), ("round.txt", lambda p: os.symlink(p, p)), ("zero.txt", lambda p: os.symlink("/dev/zero", p)), ("zero.png", lambda p: os.symlink("/dev/zero", p)), ("self.txt", lambda p: os.symlink("/proc/self/mem", p)), ("none.pdf", lambda p: os.symlink("nowhere", p)),
     ("maps.txt", lambda p: os.symlink("/proc/self/maps", p)), ("shut.txt", lambda p: (open(p, "w").write("x"), os.chmod(p, 0))), ("big.png", sparse(big, png(9, 9)[:40])), ("big.pdf", sparse(big, b"%PDF-1.5\n")), ("big.zip", sparse(big, b"PK\3\4")), ("big.mp4", sparse(big, b"\0\0\0\x18ftypisom")), ("big.mkv", sparse(big)), ("big.svg", sparse(big, svg)), ("big.docx", sparse(big, b"PK\3\4")), ("big.txt", sparse(big, b"text\n")), ("big.7z", sparse(big, b"7z\xbc\xaf\x27\x1c")), ("big.tar", sparse(big))]
def names():
    return [(n, b"some words\n") for n in (b"<b>bold&amp;.txt", b"\xff\xfe\x80.txt", b"a\nb\tc\x1b[31m.txt", "\u202etxt.exe".encode(), b"%s%n%s.txt", b"n" * 245 + b".txt", b"-rf", b" .txt ", b"$(touch x)`y`.txt")]
files += [odd, strange, names]
mine = []
for i, f in enumerate(files):
    if i % parts == part: mine += f()
random.Random(9).shuffle(mine)
for n, (name, d) in enumerate(mine):
    p = b"%04d-" % n + (name if isinstance(name, bytes) else name.encode())
    if callable(d): d(p)
    else: open(p, "wb").write(d)
print(len(mine))
