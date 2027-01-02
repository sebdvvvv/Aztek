"""Run with Aztek --script on an isolated X display. Set DROP_RESULT to an output path."""
import os
import traceback
import maya.cmds as cmds
import maya.mel as mel
from PySide6.QtCore import QMimeData, QPoint, QTimer, Qt
from PySide6.QtGui import QDragEnterEvent, QDropEvent
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QLabel

result = os.environ.get("DROP_RESULT", "out")


def check():
    try:
        graph = next(w for w in QApplication.allWidgets()
                     if w.isVisible() and w.objectName() == "nodeEditor")
        def connection_editors():
            return [w for w in QApplication.topLevelWidgets() if w.isVisible() and w.windowTitle() == "Connection Editor"]

        # Each on an empty part of the graph: placed there.
        for node, x in (("paint", 100), ("checker1", 310)):
            point = QPoint(x, 100)
            before = graph.grab().toImage()
            mime = QMimeData()
            mime.setData("application/x-aztek-shade-node", node.encode())
            args = (Qt.CopyAction, mime, Qt.MiddleButton, Qt.NoModifier)
            enter = QDragEnterEvent(point, *args)
            QApplication.sendEvent(graph, enter)
            assert enter.isAccepted(), "graph rejected the drag"
            drop = QDropEvent(point, *args)
            QApplication.sendEvent(graph, drop)
            assert drop.isAccepted(), node
            after = graph.grab().toImage()
            assert before.copy(x - 30, 95, 60, 10) != after.copy(x - 30, 95, 60, 10), node
            QTest.qWait(200)
            assert not connection_editors(), node
        # On a node that is there: the Connection Editor opens on the two, and nothing is connected.
        mime = QMimeData()
        mime.setData("application/x-aztek-shade-node", b"checker1")
        args = (QPoint(100, 100), Qt.CopyAction, mime, Qt.MiddleButton, Qt.NoModifier)
        QApplication.sendEvent(graph, QDragEnterEvent(*args))
        drop = QDropEvent(*args)
        QApplication.sendEvent(graph, drop)
        assert drop.isAccepted(), "a drop on a node"
        QTest.qWait(300)
        editor = connection_editors()[0]
        labels = {w.text() for w in editor.findChildren(QLabel)}
        assert {"Outputs: checker1", "Inputs: paint"} <= labels, labels
        assert not cmds.listConnections("checker1.outColor")
        editor.close()
        assert cmds.ls(selection=True) == ["other"], cmds.ls(selection=True)
        view = next(w for w in QApplication.allWidgets()
                    if w.isVisible() and w.metaObject().className() == "az::ViewportWidget")
        mime = QMimeData()
        mime.setData("application/x-aztek-material", b"paint")
        args = (Qt.CopyAction, mime, Qt.MiddleButton, Qt.NoModifier)
        center = view.rect().center()
        for point in (QPoint(3, 3), center):
            enter = QDragEnterEvent(point, *args)
            QApplication.sendEvent(view, enter)
            assert enter.isAccepted(), "material drag rejected"
            drop = QDropEvent(point, *args)
            QApplication.sendEvent(view, drop)
            assert drop.isAccepted() == (point == center), point
        assert cmds.ls(selection=True) == ["other"], cmds.ls(selection=True)
        cmds.hyperShade(objects="paint")
        assert cmds.ls(selection=True) == ["targetShape"], cmds.ls(selection=True)
        message = "PASS"
    except Exception:
        message = traceback.format_exc()
    with open(result, "w") as stream:
        stream.write(message)
    cmds.file(new=True, force=True)
    QApplication.quit()


cmds.polyCube(name="target", width=4, height=4, depth=4)
cmds.polyCube(name="other")
cmds.move(15, 0, 0, "other")
cmds.shadingNode("lambert", asShader=True, name="paint")
cmds.shadingNode("checker", asTexture=True, name="checker1")
cmds.select("other")
mel.eval("HypershadeWindow;")
QTimer.singleShot(1500, check)
