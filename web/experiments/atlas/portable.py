"""Package a trusted, locally built Atlas edition for offline file:// viewing."""

from base64 import b64encode
from hashlib import sha256
from html import escape
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

if len(sys.argv) != 2:
    raise SystemExit("Usage: python portable.py <atlas-build-directory>")
site = Path(sys.argv[1]).resolve(strict=True)
html = (site / "index.html").read_text(encoding="utf-8")
script = re.search(r'<script type="module" crossorigin src="(\./assets/[^"]+\.js)"></script>', html)
sheet = re.search(r'<link rel="stylesheet" crossorigin href="(\./assets/[^"]+\.css)">', html)
if not script or not sheet:
    raise ValueError("This edition expects the atlas build with one module and one stylesheet.")

js = (site / script[1]).read_text(encoding="utf-8")
# The hosted edition only downloads the real graph when it is opened. Link
# its already-built local chunks into the portable module before hashing it.
if re.search(r"\bimport\s*\(", js):
    cli = Path(__file__).resolve().parents[2] / "node_modules/rolldown/bin/cli.mjs"
    with TemporaryDirectory() as temp:
        bundle = Path(temp) / "atlas.mjs"
        subprocess.run(["node", str(cli), str(site / script[1]), "--format", "esm",
                        "--no-codeSplitting", "--minify", "--file", str(bundle)], check=True)
        js = bundle.read_text(encoding="utf-8")
css = (site / sheet[1]).read_text(encoding="utf-8")
if "</script" in js.lower() or "</style" in css.lower():
    raise ValueError("The bundle cannot be embedded verbatim.")
notices = (site / "THIRD-PARTY-NOTICES.md").read_text(encoding="utf-8")
notices += "\n\n" + (site / "greenheck-license.txt").read_text(encoding="utf-8")
digest = b64encode(sha256(js.encode("utf-8")).digest()).decode("ascii")
html = html.replace("script-src 'self'", f"script-src 'sha256-{digest}'")
html = html.replace('<link rel="license" href="./THIRD-PARTY-NOTICES.md" />', "")
html = html.replace('<link rel="license" href="./greenheck-license.txt" />', "")
html = html.replace("</body>", '<template id="third-party-notices"><pre>' + escape(notices) + "</pre></template></body>")
html = html.replace(sheet[0], "<style>" + css + "</style>")
html = html.replace(script[0], '<script type="module">' + js + "</script>")
out = site / "atlas.html"
out.write_bytes(html.encode("utf-8"))
print(out, out.stat().st_size)
