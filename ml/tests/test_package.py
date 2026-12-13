"""Packaging smoke test: the package imports under the pinned interpreter."""

import sys

import hypermesh_ml


def test_version_is_exposed() -> None:
    assert hypermesh_ml.__version__ == "0.0.0"


def test_interpreter_is_pinned_minor() -> None:
    assert sys.version_info[:2] == (3, 13)
