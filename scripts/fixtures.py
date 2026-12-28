"""Shared by the scripts that record the output of other tools as test data."""
import pathlib, re, subprocess

ROOT = pathlib.Path(__file__).parent.parent


def run(*command, text=True, **kw):
    return subprocess.run(command, check=True, capture_output=True, text=text, **kw).stdout


def write(path, tool, flags, script, records):
    """Writes one record per line below a header that says where they are from."""
    version = next(l.strip() for l in run(tool, "--version").splitlines() if re.search(r"\d\.\d", l))
    source = ", ".join(filter(None, [version, " ".join(flags)]))
    header = f"# {source}. Written by scripts/{pathlib.Path(script).name}."
    path.write_text("\n".join([header, *records]) + "\n")
    print(path, len(records), "records")
