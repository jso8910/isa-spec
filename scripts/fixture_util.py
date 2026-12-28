"""Shared subprocess and fixture-writing helpers for oracle scripts."""
import pathlib
import subprocess

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent


def run(*command, binary=False, **kw):
    """Run a command strictly and return stdout (str unless binary=True)."""
    result = subprocess.run(
        command,
        check=True,
        capture_output=True,
        text=not binary,
        **kw,
    )
    return result.stdout


def tool_version(*command):
    """First line of `<tool> --version`."""
    return run(*command, "--version").splitlines()[0].strip()


def write_records(path, header, records):
    """Write a comment header followed by one record per line."""
    path = pathlib.Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    lines = [f"# {header}", *records]
    path.write_text("\n".join(lines) + "\n")
    return len(records)
