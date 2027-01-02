#!/usr/bin/env python3
"""Builds data/fallback-icons.gresource, which is kept in the repository so that building the
program does not need glib-compile-resources."""
import pathlib
import subprocess
import tempfile

DATA = pathlib.Path(__file__).resolve().parent.parent / "data"
icons = "".join(f"<file preprocess='xml-stripblanks'>{svg.name}</file>" for svg in sorted(DATA.glob("fallback-icons/*.svg")))
xml = f"<gresources><gresource prefix='/io/github/jsunyermias/Checkpoints/icons'>{icons}</gresource></gresources>"
with tempfile.NamedTemporaryFile("w", suffix=".gresource.xml") as source:
    source.write(xml)
    source.flush()
    subprocess.run(["glib-compile-resources", f"--sourcedir={DATA / 'fallback-icons'}",
                    f"--target={DATA / 'fallback-icons.gresource'}", source.name], check=True)
