# python3 linux/tests/stderr.py /path/to/renium-headless
# Use a prepared profile with no running Wine session. The first call starts
# the shared helpers. They must release the caller's pipe when it exits.
from pathlib import Path
import subprocess
import sys
import tempfile

with tempfile.TemporaryDirectory() as folder:
    port = Path(folder) / "port.json"
    with subprocess.Popen([sys.argv[1], "--listen", port, "--idle", "0.1"], stderr=subprocess.PIPE) as listener:
        assert listener.wait(timeout=30) == 0
        listener.communicate(timeout=1)
