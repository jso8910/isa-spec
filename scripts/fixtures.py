"""Shared by the scripts that record the output of other tools as test data."""
import pathlib, subprocess

ROOT = pathlib.Path(__file__).parent.parent


def run(*command, **kw):
    return subprocess.run(command, check=True, capture_output=True, text=True, **kw).stdout


def write(path, tool, flags, script, records):
    """Writes one record per line below a header that says where they are from."""
    version = next(l.strip() for l in run(tool, "--version").splitlines() if "version" in l)
    header = f"# {version}, {' '.join(flags)}. Written by scripts/{pathlib.Path(script).name}."
    path.write_text("\n".join([header, *records]) + "\n")
    print(path, len(records), "records")
