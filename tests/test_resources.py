from pathlib import Path

from podstage import resources


def test_checkout_serves_the_repo_tree():
    """pytest runs from a checkout: the image sources the build and the
    staleness hash see are the edited ones under containers/."""
    assert resources.IS_CHECKOUT
    assert resources.ROOT == Path(__file__).resolve().parents[1]


def test_both_layouts_carry_the_same_relative_files():
    for rel in ("containers/runtime/Containerfile",
                "containers/moonshine/Containerfile",
                "host/99-podstage-virtual-inputs.rules",
                "assets/podstage.svg",
                "assets/podstage-symbolic.svg"):
        assert (resources.ROOT / rel).is_file(), rel


def test_checkout_detection_needs_pyproject_and_containers(tmp_path: Path):
    assert not resources._is_checkout(tmp_path)
    (tmp_path / "pyproject.toml").write_text("")
    assert not resources._is_checkout(tmp_path)
    (tmp_path / "containers").mkdir()
    assert resources._is_checkout(tmp_path)
