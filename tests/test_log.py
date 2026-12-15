import threading

from podstage.core import log


def test_attach_stdout_twice_prints_once(capsys):
    log.attach_stdout()
    log.attach_stdout()
    log.get("x").info("a")
    assert capsys.readouterr().out == "a\n"


def test_nothing_on_stdout_without_attach(capsys):
    log.detach_stdout()
    log.get("x").info("a")
    assert capsys.readouterr().out == ""


def test_capture_filters_by_thread():
    lines: list[str] = []
    logger = log.get("x")
    with log.capture(lines, thread_id=threading.get_ident()):
        logger.info("mine")
        t = threading.Thread(target=logger.info, args=("other",))
        t.start()
        t.join()
    assert lines == ["mine"]


def test_capture_without_thread_collects_all_and_detaches():
    lines: list[str] = []
    logger = log.get("x")
    with log.capture(lines):
        t = threading.Thread(target=logger.info, args=("other",))
        t.start()
        t.join()
    logger.info("after")
    assert lines == ["other"]
