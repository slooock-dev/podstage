"""``python -m podstage.client``: the Deck client, AppImage mode ``client``.

Arguments are read before PyQt6 is imported: ``--help`` needs neither a
display nor the system libraries Qt loads (libEGL, fontconfig).
"""

import sys

from .setup import parse_args


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    try:
        parse_args(argv)
    except SystemExit as exc:
        return exc.code if isinstance(exc.code, int) else 2
    from .ui import app
    return app.main(argv)


if __name__ == "__main__":
    raise SystemExit(main())
