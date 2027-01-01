package io.github.veloxmediastudio.velox.ui.components

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.materialIcon
import androidx.compose.material.icons.materialPath
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.vector.ImageVector

// Extracted Apache-2.0 Material Icons subset so the build avoids pulling
// material-icons-extended (35 MB / 11,105 unused icon classes).

private var _AutoMirroredFilledSort: ImageVector? = null
val Icons.AutoMirrored.Filled.Sort: ImageVector
    get() {
        _AutoMirroredFilledSort?.let { return it }
        _AutoMirroredFilledSort = materialIcon(name = "AutoMirrored.Filled.Sort", autoMirror = true) {
        materialPath {
            moveTo(3f, 18f)
            horizontalLineToRelative(6f)
            verticalLineToRelative(-2f)
            lineTo(3f, 16f)
            verticalLineToRelative(2f)
            close()
            moveTo(3f, 6f)
            verticalLineToRelative(2f)
            horizontalLineToRelative(18f)
            lineTo(21f, 6f)
            lineTo(3f, 6f)
            close()
            moveTo(3f, 13f)
            horizontalLineToRelative(12f)
            verticalLineToRelative(-2f)
            lineTo(3f, 11f)
            verticalLineToRelative(2f)
            close()
        }
        }
        return _AutoMirroredFilledSort!!
    }

private var _AutoMirroredFilledViewList: ImageVector? = null
val Icons.AutoMirrored.Filled.ViewList: ImageVector
    get() {
        _AutoMirroredFilledViewList?.let { return it }
        _AutoMirroredFilledViewList = materialIcon(name = "AutoMirrored.Filled.ViewList", autoMirror = true) {
        materialPath {
            moveTo(3f, 14f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(-4f)
            horizontalLineTo(3f)
            verticalLineTo(14f)
            close()
            moveTo(3f, 19f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(-4f)
            horizontalLineTo(3f)
            verticalLineTo(19f)
            close()
            moveTo(3f, 9f)
            horizontalLineToRelative(4f)
            verticalLineTo(5f)
            horizontalLineTo(3f)
            verticalLineTo(9f)
            close()
            moveTo(8f, 14f)
            horizontalLineToRelative(13f)
            verticalLineToRelative(-4f)
            horizontalLineTo(8f)
            verticalLineTo(14f)
            close()
            moveTo(8f, 19f)
            horizontalLineToRelative(13f)
            verticalLineToRelative(-4f)
            horizontalLineTo(8f)
            verticalLineTo(19f)
            close()
            moveTo(8f, 5f)
            verticalLineToRelative(4f)
            horizontalLineToRelative(13f)
            verticalLineTo(5f)
            horizontalLineTo(8f)
            close()
        }
        }
        return _AutoMirroredFilledViewList!!
    }

private var _FilledArrowDownward: ImageVector? = null
val Icons.Filled.ArrowDownward: ImageVector
    get() {
        _FilledArrowDownward?.let { return it }
        _FilledArrowDownward = materialIcon(name = "Filled.ArrowDownward", autoMirror = false) {
        materialPath {
            moveTo(20f, 12f)
            lineToRelative(-1.41f, -1.41f)
            lineTo(13f, 16.17f)
            verticalLineTo(4f)
            horizontalLineToRelative(-2f)
            verticalLineToRelative(12.17f)
            lineToRelative(-5.58f, -5.59f)
            lineTo(4f, 12f)
            lineToRelative(8f, 8f)
            lineToRelative(8f, -8f)
            close()
        }
        }
        return _FilledArrowDownward!!
    }

private var _FilledArrowUpward: ImageVector? = null
val Icons.Filled.ArrowUpward: ImageVector
    get() {
        _FilledArrowUpward?.let { return it }
        _FilledArrowUpward = materialIcon(name = "Filled.ArrowUpward", autoMirror = false) {
        materialPath {
            moveTo(4f, 12f)
            lineToRelative(1.41f, 1.41f)
            lineTo(11f, 7.83f)
            verticalLineTo(20f)
            horizontalLineToRelative(2f)
            verticalLineTo(7.83f)
            lineToRelative(5.58f, 5.59f)
            lineTo(20f, 12f)
            lineToRelative(-8f, -8f)
            lineToRelative(-8f, 8f)
            close()
        }
        }
        return _FilledArrowUpward!!
    }

private var _FilledAudiotrack: ImageVector? = null
val Icons.Filled.Audiotrack: ImageVector
    get() {
        _FilledAudiotrack?.let { return it }
        _FilledAudiotrack = materialIcon(name = "Filled.Audiotrack", autoMirror = false) {
        materialPath {
            moveTo(12f, 3f)
            verticalLineToRelative(9.28f)
            curveToRelative(-0.47f, -0.17f, -0.97f, -0.28f, -1.5f, -0.28f)
            curveTo(8.01f, 12f, 6f, 14.01f, 6f, 16.5f)
            reflectiveCurveTo(8.01f, 21f, 10.5f, 21f)
            curveToRelative(2.31f, 0f, 4.2f, -1.75f, 4.45f, -4f)
            horizontalLineTo(15f)
            verticalLineTo(6f)
            horizontalLineToRelative(4f)
            verticalLineTo(3f)
            horizontalLineToRelative(-7f)
            close()
        }
        }
        return _FilledAudiotrack!!
    }

private var _FilledChevronRight: ImageVector? = null
val Icons.Filled.ChevronRight: ImageVector
    get() {
        _FilledChevronRight?.let { return it }
        _FilledChevronRight = materialIcon(name = "Filled.ChevronRight", autoMirror = false) {
        materialPath {
            moveTo(10f, 6f)
            lineTo(8.59f, 7.41f)
            lineTo(13.17f, 12f)
            lineToRelative(-4.58f, 4.59f)
            lineTo(10f, 18f)
            lineToRelative(6f, -6f)
            close()
        }
        }
        return _FilledChevronRight!!
    }

private var _FilledDns: ImageVector? = null
val Icons.Filled.Dns: ImageVector
    get() {
        _FilledDns?.let { return it }
        _FilledDns = materialIcon(name = "Filled.Dns", autoMirror = false) {
        materialPath {
            moveTo(20f, 13f)
            horizontalLineTo(4f)
            curveToRelative(-0.55f, 0f, -1f, 0.45f, -1f, 1f)
            verticalLineToRelative(6f)
            curveToRelative(0f, 0.55f, 0.45f, 1f, 1f, 1f)
            horizontalLineToRelative(16f)
            curveToRelative(0.55f, 0f, 1f, -0.45f, 1f, -1f)
            verticalLineToRelative(-6f)
            curveToRelative(0f, -0.55f, -0.45f, -1f, -1f, -1f)
            close()
            moveTo(7f, 19f)
            curveToRelative(-1.1f, 0f, -2f, -0.9f, -2f, -2f)
            reflectiveCurveToRelative(0.9f, -2f, 2f, -2f)
            reflectiveCurveToRelative(2f, 0.9f, 2f, 2f)
            reflectiveCurveToRelative(-0.9f, 2f, -2f, 2f)
            close()
            moveTo(20f, 3f)
            horizontalLineTo(4f)
            curveToRelative(-0.55f, 0f, -1f, 0.45f, -1f, 1f)
            verticalLineToRelative(6f)
            curveToRelative(0f, 0.55f, 0.45f, 1f, 1f, 1f)
            horizontalLineToRelative(16f)
            curveToRelative(0.55f, 0f, 1f, -0.45f, 1f, -1f)
            verticalLineTo(4f)
            curveToRelative(0f, -0.55f, -0.45f, -1f, -1f, -1f)
            close()
            moveTo(7f, 9f)
            curveToRelative(-1.1f, 0f, -2f, -0.9f, -2f, -2f)
            reflectiveCurveToRelative(0.9f, -2f, 2f, -2f)
            reflectiveCurveToRelative(2f, 0.9f, 2f, 2f)
            reflectiveCurveToRelative(-0.9f, 2f, -2f, 2f)
            close()
        }
        }
        return _FilledDns!!
    }

private var _FilledFastForward: ImageVector? = null
val Icons.Filled.FastForward: ImageVector
    get() {
        _FilledFastForward?.let { return it }
        _FilledFastForward = materialIcon(name = "Filled.FastForward", autoMirror = false) {
        materialPath {
            moveTo(4f, 18f)
            lineToRelative(8.5f, -6f)
            lineTo(4f, 6f)
            verticalLineToRelative(12f)
            close()
            moveTo(13f, 6f)
            verticalLineToRelative(12f)
            lineToRelative(8.5f, -6f)
            lineTo(13f, 6f)
            close()
        }
        }
        return _FilledFastForward!!
    }

private var _FilledFolder: ImageVector? = null
val Icons.Filled.Folder: ImageVector
    get() {
        _FilledFolder?.let { return it }
        _FilledFolder = materialIcon(name = "Filled.Folder", autoMirror = false) {
        materialPath {
            moveTo(10f, 4f)
            horizontalLineTo(4f)
            curveToRelative(-1.1f, 0f, -1.99f, 0.9f, -1.99f, 2f)
            lineTo(2f, 18f)
            curveToRelative(0f, 1.1f, 0.9f, 2f, 2f, 2f)
            horizontalLineToRelative(16f)
            curveToRelative(1.1f, 0f, 2f, -0.9f, 2f, -2f)
            verticalLineTo(8f)
            curveToRelative(0f, -1.1f, -0.9f, -2f, -2f, -2f)
            horizontalLineToRelative(-8f)
            lineToRelative(-2f, -2f)
            close()
        }
        }
        return _FilledFolder!!
    }

private var _FilledForward30: ImageVector? = null
val Icons.Filled.Forward30: ImageVector
    get() {
        _FilledForward30?.let { return it }
        _FilledForward30 = materialIcon(name = "Filled.Forward30", autoMirror = false) {
        materialPath {
            moveTo(18f, 13f)
            curveToRelative(0f, 3.31f, -2.69f, 6f, -6f, 6f)
            reflectiveCurveToRelative(-6f, -2.69f, -6f, -6f)
            reflectiveCurveToRelative(2.69f, -6f, 6f, -6f)
            verticalLineToRelative(4f)
            lineToRelative(5f, -5f)
            lineToRelative(-5f, -5f)
            verticalLineToRelative(4f)
            curveToRelative(-4.42f, 0f, -8f, 3.58f, -8f, 8f)
            curveToRelative(0f, 4.42f, 3.58f, 8f, 8f, 8f)
            reflectiveCurveToRelative(8f, -3.58f, 8f, -8f)
            horizontalLineTo(18f)
            close()
        }
        materialPath {
            moveTo(10.06f, 15.38f)
            curveToRelative(-0.29f, 0f, -0.62f, -0.17f, -0.62f, -0.54f)
            horizontalLineTo(8.59f)
            curveToRelative(0f, 0.97f, 0.9f, 1.23f, 1.45f, 1.23f)
            curveToRelative(0.87f, 0f, 1.51f, -0.46f, 1.51f, -1.25f)
            curveToRelative(0f, -0.66f, -0.45f, -0.9f, -0.71f, -1f)
            curveToRelative(0.11f, -0.05f, 0.65f, -0.32f, 0.65f, -0.92f)
            curveToRelative(0f, -0.21f, -0.05f, -1.22f, -1.44f, -1.22f)
            curveToRelative(-0.62f, 0f, -1.4f, 0.35f, -1.4f, 1.16f)
            horizontalLineToRelative(0.85f)
            curveToRelative(0f, -0.34f, 0.31f, -0.48f, 0.57f, -0.48f)
            curveToRelative(0.59f, 0f, 0.58f, 0.5f, 0.58f, 0.54f)
            curveToRelative(0f, 0.52f, -0.41f, 0.59f, -0.63f, 0.59f)
            horizontalLineTo(9.56f)
            verticalLineToRelative(0.66f)
            horizontalLineToRelative(0.45f)
            curveToRelative(0.65f, 0f, 0.7f, 0.42f, 0.7f, 0.64f)
            curveTo(10.71f, 15.11f, 10.5f, 15.38f, 10.06f, 15.38f)
            close()
        }
        materialPath {
            moveTo(13.85f, 11.68f)
            curveToRelative(-0.14f, 0f, -1.44f, -0.08f, -1.44f, 1.82f)
            verticalLineToRelative(0.74f)
            curveToRelative(0f, 1.9f, 1.31f, 1.82f, 1.44f, 1.82f)
            curveToRelative(0.14f, 0f, 1.44f, 0.09f, 1.44f, -1.82f)
            verticalLineTo(13.5f)
            curveTo(15.3f, 11.59f, 13.99f, 11.68f, 13.85f, 11.68f)
            close()
            moveTo(14.45f, 14.35f)
            curveToRelative(0f, 0.77f, -0.21f, 1.03f, -0.59f, 1.03f)
            curveToRelative(-0.38f, 0f, -0.6f, -0.26f, -0.6f, -1.03f)
            verticalLineToRelative(-0.97f)
            curveToRelative(0f, -0.75f, 0.22f, -1.01f, 0.59f, -1.01f)
            curveToRelative(0.38f, 0f, 0.6f, 0.26f, 0.6f, 1.01f)
            verticalLineTo(14.35f)
            close()
        }
        }
        return _FilledForward30!!
    }

private var _FilledGridView: ImageVector? = null
val Icons.Filled.GridView: ImageVector
    get() {
        _FilledGridView?.let { return it }
        _FilledGridView = materialIcon(name = "Filled.GridView", autoMirror = false) {
        materialPath(pathFillType = PathFillType.EvenOdd) {
            moveTo(3f, 3f)
            verticalLineToRelative(8f)
            horizontalLineToRelative(8f)
            lineTo(11f, 3f)
            lineTo(3f, 3f)
            close()
            moveTo(9f, 9f)
            lineTo(5f, 9f)
            lineTo(5f, 5f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(4f)
            close()
            moveTo(3f, 13f)
            verticalLineToRelative(8f)
            horizontalLineToRelative(8f)
            verticalLineToRelative(-8f)
            lineTo(3f, 13f)
            close()
            moveTo(9f, 19f)
            lineTo(5f, 19f)
            verticalLineToRelative(-4f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(4f)
            close()
            moveTo(13f, 3f)
            verticalLineToRelative(8f)
            horizontalLineToRelative(8f)
            lineTo(21f, 3f)
            horizontalLineToRelative(-8f)
            close()
            moveTo(19f, 9f)
            horizontalLineToRelative(-4f)
            lineTo(15f, 5f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(4f)
            close()
            moveTo(13f, 13f)
            verticalLineToRelative(8f)
            horizontalLineToRelative(8f)
            verticalLineToRelative(-8f)
            horizontalLineToRelative(-8f)
            close()
            moveTo(19f, 19f)
            horizontalLineToRelative(-4f)
            verticalLineToRelative(-4f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(4f)
            close()
        }
        }
        return _FilledGridView!!
    }

private var _FilledHistory: ImageVector? = null
val Icons.Filled.History: ImageVector
    get() {
        _FilledHistory?.let { return it }
        _FilledHistory = materialIcon(name = "Filled.History", autoMirror = false) {
        materialPath {
            moveTo(13f, 3f)
            curveToRelative(-4.97f, 0f, -9f, 4.03f, -9f, 9f)
            lineTo(1f, 12f)
            lineToRelative(3.89f, 3.89f)
            lineToRelative(0.07f, 0.14f)
            lineTo(9f, 12f)
            lineTo(6f, 12f)
            curveToRelative(0f, -3.87f, 3.13f, -7f, 7f, -7f)
            reflectiveCurveToRelative(7f, 3.13f, 7f, 7f)
            reflectiveCurveToRelative(-3.13f, 7f, -7f, 7f)
            curveToRelative(-1.93f, 0f, -3.68f, -0.79f, -4.94f, -2.06f)
            lineToRelative(-1.42f, 1.42f)
            curveTo(8.27f, 19.99f, 10.51f, 21f, 13f, 21f)
            curveToRelative(4.97f, 0f, 9f, -4.03f, 9f, -9f)
            reflectiveCurveToRelative(-4.03f, -9f, -9f, -9f)
            close()
            moveTo(12f, 8f)
            verticalLineToRelative(5f)
            lineToRelative(4.28f, 2.54f)
            lineToRelative(0.72f, -1.21f)
            lineToRelative(-3.5f, -2.08f)
            lineTo(13.5f, 8f)
            lineTo(12f, 8f)
            close()
        }
        }
        return _FilledHistory!!
    }

private var _FilledLockOpen: ImageVector? = null
val Icons.Filled.LockOpen: ImageVector
    get() {
        _FilledLockOpen?.let { return it }
        _FilledLockOpen = materialIcon(name = "Filled.LockOpen", autoMirror = false) {
        materialPath {
            moveTo(12f, 17f)
            curveToRelative(1.1f, 0f, 2f, -0.9f, 2f, -2f)
            reflectiveCurveToRelative(-0.9f, -2f, -2f, -2f)
            reflectiveCurveToRelative(-2f, 0.9f, -2f, 2f)
            reflectiveCurveToRelative(0.9f, 2f, 2f, 2f)
            close()
            moveTo(18f, 8f)
            horizontalLineToRelative(-1f)
            lineTo(17f, 6f)
            curveToRelative(0f, -2.76f, -2.24f, -5f, -5f, -5f)
            reflectiveCurveTo(7f, 3.24f, 7f, 6f)
            horizontalLineToRelative(1.9f)
            curveToRelative(0f, -1.71f, 1.39f, -3.1f, 3.1f, -3.1f)
            curveToRelative(1.71f, 0f, 3.1f, 1.39f, 3.1f, 3.1f)
            verticalLineToRelative(2f)
            lineTo(6f, 8f)
            curveToRelative(-1.1f, 0f, -2f, 0.9f, -2f, 2f)
            verticalLineToRelative(10f)
            curveToRelative(0f, 1.1f, 0.9f, 2f, 2f, 2f)
            horizontalLineToRelative(12f)
            curveToRelative(1.1f, 0f, 2f, -0.9f, 2f, -2f)
            lineTo(20f, 10f)
            curveToRelative(0f, -1.1f, -0.9f, -2f, -2f, -2f)
            close()
            moveTo(18f, 20f)
            lineTo(6f, 20f)
            lineTo(6f, 10f)
            horizontalLineToRelative(12f)
            verticalLineToRelative(10f)
            close()
        }
        }
        return _FilledLockOpen!!
    }

private var _FilledMoreHoriz: ImageVector? = null
val Icons.Filled.MoreHoriz: ImageVector
    get() {
        _FilledMoreHoriz?.let { return it }
        _FilledMoreHoriz = materialIcon(name = "Filled.MoreHoriz", autoMirror = false) {
        materialPath {
            moveTo(6f, 10f)
            curveToRelative(-1.1f, 0f, -2f, 0.9f, -2f, 2f)
            reflectiveCurveToRelative(0.9f, 2f, 2f, 2f)
            reflectiveCurveToRelative(2f, -0.9f, 2f, -2f)
            reflectiveCurveToRelative(-0.9f, -2f, -2f, -2f)
            close()
            moveTo(18f, 10f)
            curveToRelative(-1.1f, 0f, -2f, 0.9f, -2f, 2f)
            reflectiveCurveToRelative(0.9f, 2f, 2f, 2f)
            reflectiveCurveToRelative(2f, -0.9f, 2f, -2f)
            reflectiveCurveToRelative(-0.9f, -2f, -2f, -2f)
            close()
            moveTo(12f, 10f)
            curveToRelative(-1.1f, 0f, -2f, 0.9f, -2f, 2f)
            reflectiveCurveToRelative(0.9f, 2f, 2f, 2f)
            reflectiveCurveToRelative(2f, -0.9f, 2f, -2f)
            reflectiveCurveToRelative(-0.9f, -2f, -2f, -2f)
            close()
        }
        }
        return _FilledMoreHoriz!!
    }

private var _FilledMovie: ImageVector? = null
val Icons.Filled.Movie: ImageVector
    get() {
        _FilledMovie?.let { return it }
        _FilledMovie = materialIcon(name = "Filled.Movie", autoMirror = false) {
        materialPath {
            moveTo(18f, 4f)
            lineToRelative(2f, 4f)
            horizontalLineToRelative(-3f)
            lineToRelative(-2f, -4f)
            horizontalLineToRelative(-2f)
            lineToRelative(2f, 4f)
            horizontalLineToRelative(-3f)
            lineToRelative(-2f, -4f)
            horizontalLineTo(8f)
            lineToRelative(2f, 4f)
            horizontalLineTo(7f)
            lineTo(5f, 4f)
            horizontalLineTo(4f)
            curveToRelative(-1.1f, 0f, -1.99f, 0.9f, -1.99f, 2f)
            lineTo(2f, 18f)
            curveToRelative(0f, 1.1f, 0.9f, 2f, 2f, 2f)
            horizontalLineToRelative(16f)
            curveToRelative(1.1f, 0f, 2f, -0.9f, 2f, -2f)
            verticalLineTo(4f)
            horizontalLineToRelative(-4f)
            close()
        }
        }
        return _FilledMovie!!
    }

private var _FilledPause: ImageVector? = null
val Icons.Filled.Pause: ImageVector
    get() {
        _FilledPause?.let { return it }
        _FilledPause = materialIcon(name = "Filled.Pause", autoMirror = false) {
        materialPath {
            moveTo(6f, 19f)
            horizontalLineToRelative(4f)
            lineTo(10f, 5f)
            lineTo(6f, 5f)
            verticalLineToRelative(14f)
            close()
            moveTo(14f, 5f)
            verticalLineToRelative(14f)
            horizontalLineToRelative(4f)
            lineTo(18f, 5f)
            horizontalLineToRelative(-4f)
            close()
        }
        }
        return _FilledPause!!
    }

private var _FilledPhoneAndroid: ImageVector? = null
val Icons.Filled.PhoneAndroid: ImageVector
    get() {
        _FilledPhoneAndroid?.let { return it }
        _FilledPhoneAndroid = materialIcon(name = "Filled.PhoneAndroid", autoMirror = false) {
        materialPath {
            moveTo(16f, 1f)
            lineTo(8f, 1f)
            curveTo(6.34f, 1f, 5f, 2.34f, 5f, 4f)
            verticalLineToRelative(16f)
            curveToRelative(0f, 1.66f, 1.34f, 3f, 3f, 3f)
            horizontalLineToRelative(8f)
            curveToRelative(1.66f, 0f, 3f, -1.34f, 3f, -3f)
            lineTo(19f, 4f)
            curveToRelative(0f, -1.66f, -1.34f, -3f, -3f, -3f)
            close()
            moveTo(14f, 21f)
            horizontalLineToRelative(-4f)
            verticalLineToRelative(-1f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(1f)
            close()
            moveTo(17.25f, 18f)
            lineTo(6.75f, 18f)
            lineTo(6.75f, 4f)
            horizontalLineToRelative(10.5f)
            verticalLineToRelative(14f)
            close()
        }
        }
        return _FilledPhoneAndroid!!
    }

private var _FilledPushPin: ImageVector? = null
val Icons.Filled.PushPin: ImageVector
    get() {
        _FilledPushPin?.let { return it }
        _FilledPushPin = materialIcon(name = "Filled.PushPin", autoMirror = false) {
        materialPath(pathFillType = PathFillType.EvenOdd) {
            moveTo(16f, 9f)
            verticalLineTo(4f)
            lineToRelative(1f, 0f)
            curveToRelative(0.55f, 0f, 1f, -0.45f, 1f, -1f)
            verticalLineToRelative(0f)
            curveToRelative(0f, -0.55f, -0.45f, -1f, -1f, -1f)
            horizontalLineTo(7f)
            curveTo(6.45f, 2f, 6f, 2.45f, 6f, 3f)
            verticalLineToRelative(0f)
            curveToRelative(0f, 0.55f, 0.45f, 1f, 1f, 1f)
            lineToRelative(1f, 0f)
            verticalLineToRelative(5f)
            curveToRelative(0f, 1.66f, -1.34f, 3f, -3f, 3f)
            horizontalLineToRelative(0f)
            verticalLineToRelative(2f)
            horizontalLineToRelative(5.97f)
            verticalLineToRelative(7f)
            lineToRelative(1f, 1f)
            lineToRelative(1f, -1f)
            verticalLineToRelative(-7f)
            horizontalLineTo(19f)
            verticalLineToRelative(-2f)
            horizontalLineToRelative(0f)
            curveTo(17.34f, 12f, 16f, 10.66f, 16f, 9f)
            close()
        }
        }
        return _FilledPushPin!!
    }

private var _FilledReplay: ImageVector? = null
val Icons.Filled.Replay: ImageVector
    get() {
        _FilledReplay?.let { return it }
        _FilledReplay = materialIcon(name = "Filled.Replay", autoMirror = false) {
        materialPath {
            moveTo(12f, 5f)
            verticalLineTo(1f)
            lineTo(7f, 6f)
            lineToRelative(5f, 5f)
            verticalLineTo(7f)
            curveToRelative(3.31f, 0f, 6f, 2.69f, 6f, 6f)
            reflectiveCurveToRelative(-2.69f, 6f, -6f, 6f)
            reflectiveCurveToRelative(-6f, -2.69f, -6f, -6f)
            horizontalLineTo(4f)
            curveToRelative(0f, 4.42f, 3.58f, 8f, 8f, 8f)
            reflectiveCurveToRelative(8f, -3.58f, 8f, -8f)
            reflectiveCurveToRelative(-3.58f, -8f, -8f, -8f)
            close()
        }
        }
        return _FilledReplay!!
    }

private var _FilledReplay10: ImageVector? = null
val Icons.Filled.Replay10: ImageVector
    get() {
        _FilledReplay10?.let { return it }
        _FilledReplay10 = materialIcon(name = "Filled.Replay10", autoMirror = false) {
        materialPath {
            moveTo(11.99f, 5f)
            verticalLineTo(1f)
            lineToRelative(-5f, 5f)
            lineToRelative(5f, 5f)
            verticalLineTo(7f)
            curveToRelative(3.31f, 0f, 6f, 2.69f, 6f, 6f)
            reflectiveCurveToRelative(-2.69f, 6f, -6f, 6f)
            reflectiveCurveToRelative(-6f, -2.69f, -6f, -6f)
            horizontalLineToRelative(-2f)
            curveToRelative(0f, 4.42f, 3.58f, 8f, 8f, 8f)
            reflectiveCurveToRelative(8f, -3.58f, 8f, -8f)
            reflectiveCurveTo(16.41f, 5f, 11.99f, 5f)
            close()
        }
        materialPath {
            moveTo(10.89f, 16f)
            horizontalLineToRelative(-0.85f)
            verticalLineToRelative(-3.26f)
            lineToRelative(-1.01f, 0.31f)
            verticalLineToRelative(-0.69f)
            lineToRelative(1.77f, -0.63f)
            horizontalLineToRelative(0.09f)
            verticalLineTo(16f)
            close()
        }
        materialPath {
            moveTo(15.17f, 14.24f)
            curveToRelative(0f, 0.32f, -0.03f, 0.6f, -0.1f, 0.82f)
            reflectiveCurveToRelative(-0.17f, 0.42f, -0.29f, 0.57f)
            reflectiveCurveToRelative(-0.28f, 0.26f, -0.45f, 0.33f)
            reflectiveCurveToRelative(-0.37f, 0.1f, -0.59f, 0.1f)
            reflectiveCurveToRelative(-0.41f, -0.03f, -0.59f, -0.1f)
            reflectiveCurveToRelative(-0.33f, -0.18f, -0.46f, -0.33f)
            reflectiveCurveToRelative(-0.23f, -0.34f, -0.3f, -0.57f)
            reflectiveCurveToRelative(-0.11f, -0.5f, -0.11f, -0.82f)
            verticalLineTo(13.5f)
            curveToRelative(0f, -0.32f, 0.03f, -0.6f, 0.1f, -0.82f)
            reflectiveCurveToRelative(0.17f, -0.42f, 0.29f, -0.57f)
            reflectiveCurveToRelative(0.28f, -0.26f, 0.45f, -0.33f)
            reflectiveCurveToRelative(0.37f, -0.1f, 0.59f, -0.1f)
            reflectiveCurveToRelative(0.41f, 0.03f, 0.59f, 0.1f)
            curveToRelative(0.18f, 0.07f, 0.33f, 0.18f, 0.46f, 0.33f)
            reflectiveCurveToRelative(0.23f, 0.34f, 0.3f, 0.57f)
            reflectiveCurveToRelative(0.11f, 0.5f, 0.11f, 0.82f)
            verticalLineTo(14.24f)
            close()
            moveTo(14.32f, 13.38f)
            curveToRelative(0f, -0.19f, -0.01f, -0.35f, -0.04f, -0.48f)
            reflectiveCurveToRelative(-0.07f, -0.23f, -0.12f, -0.31f)
            reflectiveCurveToRelative(-0.11f, -0.14f, -0.19f, -0.17f)
            reflectiveCurveToRelative(-0.16f, -0.05f, -0.25f, -0.05f)
            reflectiveCurveToRelative(-0.18f, 0.02f, -0.25f, 0.05f)
            reflectiveCurveToRelative(-0.14f, 0.09f, -0.19f, 0.17f)
            reflectiveCurveToRelative(-0.09f, 0.18f, -0.12f, 0.31f)
            reflectiveCurveToRelative(-0.04f, 0.29f, -0.04f, 0.48f)
            verticalLineToRelative(0.97f)
            curveToRelative(0f, 0.19f, 0.01f, 0.35f, 0.04f, 0.48f)
            reflectiveCurveToRelative(0.07f, 0.24f, 0.12f, 0.32f)
            reflectiveCurveToRelative(0.11f, 0.14f, 0.19f, 0.17f)
            reflectiveCurveToRelative(0.16f, 0.05f, 0.25f, 0.05f)
            reflectiveCurveToRelative(0.18f, -0.02f, 0.25f, -0.05f)
            reflectiveCurveToRelative(0.14f, -0.09f, 0.19f, -0.17f)
            reflectiveCurveToRelative(0.09f, -0.19f, 0.11f, -0.32f)
            reflectiveCurveToRelative(0.04f, -0.29f, 0.04f, -0.48f)
            verticalLineTo(13.38f)
            close()
        }
        }
        return _FilledReplay10!!
    }

private var _FilledSkipNext: ImageVector? = null
val Icons.Filled.SkipNext: ImageVector
    get() {
        _FilledSkipNext?.let { return it }
        _FilledSkipNext = materialIcon(name = "Filled.SkipNext", autoMirror = false) {
        materialPath {
            moveTo(6f, 18f)
            lineToRelative(8.5f, -6f)
            lineTo(6f, 6f)
            verticalLineToRelative(12f)
            close()
            moveTo(16f, 6f)
            verticalLineToRelative(12f)
            horizontalLineToRelative(2f)
            verticalLineTo(6f)
            horizontalLineToRelative(-2f)
            close()
        }
        }
        return _FilledSkipNext!!
    }

private var _FilledSkipPrevious: ImageVector? = null
val Icons.Filled.SkipPrevious: ImageVector
    get() {
        _FilledSkipPrevious?.let { return it }
        _FilledSkipPrevious = materialIcon(name = "Filled.SkipPrevious", autoMirror = false) {
        materialPath {
            moveTo(6f, 6f)
            horizontalLineToRelative(2f)
            verticalLineToRelative(12f)
            lineTo(6f, 18f)
            close()
            moveTo(9.5f, 12f)
            lineToRelative(8.5f, 6f)
            lineTo(18f, 6f)
            close()
        }
        }
        return _FilledSkipPrevious!!
    }

private var _FilledSpeed: ImageVector? = null
val Icons.Filled.Speed: ImageVector
    get() {
        _FilledSpeed?.let { return it }
        _FilledSpeed = materialIcon(name = "Filled.Speed", autoMirror = false) {
        materialPath {
            moveTo(20.38f, 8.57f)
            lineToRelative(-1.23f, 1.85f)
            arcToRelative(8f, 8f, 0f, false, true, -0.22f, 7.58f)
            lineTo(5.07f, 18f)
            arcTo(8f, 8f, 0f, false, true, 15.58f, 6.85f)
            lineToRelative(1.85f, -1.23f)
            arcTo(10f, 10f, 0f, false, false, 3.35f, 19f)
            arcToRelative(2f, 2f, 0f, false, false, 1.72f, 1f)
            horizontalLineToRelative(13.85f)
            arcToRelative(2f, 2f, 0f, false, false, 1.74f, -1f)
            arcToRelative(10f, 10f, 0f, false, false, -0.27f, -10.44f)
            close()
            moveTo(10.59f, 15.41f)
            arcToRelative(2f, 2f, 0f, false, false, 2.83f, 0f)
            lineToRelative(5.66f, -8.49f)
            lineToRelative(-8.49f, 5.66f)
            arcToRelative(2f, 2f, 0f, false, false, 0f, 2.83f)
            close()
        }
        }
        return _FilledSpeed!!
    }

private var _FilledSubtitles: ImageVector? = null
val Icons.Filled.Subtitles: ImageVector
    get() {
        _FilledSubtitles?.let { return it }
        _FilledSubtitles = materialIcon(name = "Filled.Subtitles", autoMirror = false) {
        materialPath {
            moveTo(20f, 4f)
            lineTo(4f, 4f)
            curveToRelative(-1.1f, 0f, -2f, 0.9f, -2f, 2f)
            verticalLineToRelative(12f)
            curveToRelative(0f, 1.1f, 0.9f, 2f, 2f, 2f)
            horizontalLineToRelative(16f)
            curveToRelative(1.1f, 0f, 2f, -0.9f, 2f, -2f)
            lineTo(22f, 6f)
            curveToRelative(0f, -1.1f, -0.9f, -2f, -2f, -2f)
            close()
            moveTo(4f, 12f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(2f)
            lineTo(4f, 14f)
            verticalLineToRelative(-2f)
            close()
            moveTo(14f, 18f)
            lineTo(4f, 18f)
            verticalLineToRelative(-2f)
            horizontalLineToRelative(10f)
            verticalLineToRelative(2f)
            close()
            moveTo(20f, 18f)
            horizontalLineToRelative(-4f)
            verticalLineToRelative(-2f)
            horizontalLineToRelative(4f)
            verticalLineToRelative(2f)
            close()
            moveTo(20f, 14f)
            lineTo(10f, 14f)
            verticalLineToRelative(-2f)
            horizontalLineToRelative(10f)
            verticalLineToRelative(2f)
            close()
        }
        }
        return _FilledSubtitles!!
    }

private var _FilledVideoFile: ImageVector? = null
val Icons.Filled.VideoFile: ImageVector
    get() {
        _FilledVideoFile?.let { return it }
        _FilledVideoFile = materialIcon(name = "Filled.VideoFile", autoMirror = false) {
        materialPath {
            moveTo(14f, 2f)
            horizontalLineTo(6.01f)
            curveToRelative(-1.1f, 0f, -2f, 0.89f, -2f, 2f)
            lineTo(4f, 20f)
            curveToRelative(0f, 1.1f, 0.9f, 2f, 2f, 2f)
            horizontalLineToRelative(12f)
            curveToRelative(1.1f, 0f, 2f, -0.9f, 2f, -2f)
            verticalLineTo(8f)
            lineTo(14f, 2f)
            close()
            moveTo(13f, 9f)
            verticalLineTo(3.5f)
            lineTo(18.5f, 9f)
            horizontalLineTo(13f)
            close()
            moveTo(14f, 14f)
            lineToRelative(2f, -1.06f)
            verticalLineToRelative(4.12f)
            lineTo(14f, 16f)
            verticalLineToRelative(1f)
            curveToRelative(0f, 0.55f, -0.45f, 1f, -1f, 1f)
            horizontalLineTo(9f)
            curveToRelative(-0.55f, 0f, -1f, -0.45f, -1f, -1f)
            verticalLineToRelative(-4f)
            curveToRelative(0f, -0.55f, 0.45f, -1f, 1f, -1f)
            horizontalLineToRelative(4f)
            curveToRelative(0.55f, 0f, 1f, 0.45f, 1f, 1f)
            verticalLineTo(14f)
            close()
        }
        }
        return _FilledVideoFile!!
    }

private var _FilledVisibility: ImageVector? = null
val Icons.Filled.Visibility: ImageVector
    get() {
        _FilledVisibility?.let { return it }
        _FilledVisibility = materialIcon(name = "Filled.Visibility", autoMirror = false) {
        materialPath {
            moveTo(12f, 4.5f)
            curveTo(7f, 4.5f, 2.73f, 7.61f, 1f, 12f)
            curveToRelative(1.73f, 4.39f, 6f, 7.5f, 11f, 7.5f)
            reflectiveCurveToRelative(9.27f, -3.11f, 11f, -7.5f)
            curveToRelative(-1.73f, -4.39f, -6f, -7.5f, -11f, -7.5f)
            close()
            moveTo(12f, 17f)
            curveToRelative(-2.76f, 0f, -5f, -2.24f, -5f, -5f)
            reflectiveCurveToRelative(2.24f, -5f, 5f, -5f)
            reflectiveCurveToRelative(5f, 2.24f, 5f, 5f)
            reflectiveCurveToRelative(-2.24f, 5f, -5f, 5f)
            close()
            moveTo(12f, 9f)
            curveToRelative(-1.66f, 0f, -3f, 1.34f, -3f, 3f)
            reflectiveCurveToRelative(1.34f, 3f, 3f, 3f)
            reflectiveCurveToRelative(3f, -1.34f, 3f, -3f)
            reflectiveCurveToRelative(-1.34f, -3f, -3f, -3f)
            close()
        }
        }
        return _FilledVisibility!!
    }

private var _FilledVisibilityOff: ImageVector? = null
val Icons.Filled.VisibilityOff: ImageVector
    get() {
        _FilledVisibilityOff?.let { return it }
        _FilledVisibilityOff = materialIcon(name = "Filled.VisibilityOff", autoMirror = false) {
        materialPath {
            moveTo(12f, 7f)
            curveToRelative(2.76f, 0f, 5f, 2.24f, 5f, 5f)
            curveToRelative(0f, 0.65f, -0.13f, 1.26f, -0.36f, 1.83f)
            lineToRelative(2.92f, 2.92f)
            curveToRelative(1.51f, -1.26f, 2.7f, -2.89f, 3.43f, -4.75f)
            curveToRelative(-1.73f, -4.39f, -6f, -7.5f, -11f, -7.5f)
            curveToRelative(-1.4f, 0f, -2.74f, 0.25f, -3.98f, 0.7f)
            lineToRelative(2.16f, 2.16f)
            curveTo(10.74f, 7.13f, 11.35f, 7f, 12f, 7f)
            close()
            moveTo(2f, 4.27f)
            lineToRelative(2.28f, 2.28f)
            lineToRelative(0.46f, 0.46f)
            curveTo(3.08f, 8.3f, 1.78f, 10.02f, 1f, 12f)
            curveToRelative(1.73f, 4.39f, 6f, 7.5f, 11f, 7.5f)
            curveToRelative(1.55f, 0f, 3.03f, -0.3f, 4.38f, -0.84f)
            lineToRelative(0.42f, 0.42f)
            lineTo(19.73f, 22f)
            lineTo(21f, 20.73f)
            lineTo(3.27f, 3f)
            lineTo(2f, 4.27f)
            close()
            moveTo(7.53f, 9.8f)
            lineToRelative(1.55f, 1.55f)
            curveToRelative(-0.05f, 0.21f, -0.08f, 0.43f, -0.08f, 0.65f)
            curveToRelative(0f, 1.66f, 1.34f, 3f, 3f, 3f)
            curveToRelative(0.22f, 0f, 0.44f, -0.03f, 0.65f, -0.08f)
            lineToRelative(1.55f, 1.55f)
            curveToRelative(-0.67f, 0.33f, -1.41f, 0.53f, -2.2f, 0.53f)
            curveToRelative(-2.76f, 0f, -5f, -2.24f, -5f, -5f)
            curveToRelative(0f, -0.79f, 0.2f, -1.53f, 0.53f, -2.2f)
            close()
            moveTo(11.84f, 9.02f)
            lineToRelative(3.15f, 3.15f)
            lineToRelative(0.02f, -0.16f)
            curveToRelative(0f, -1.66f, -1.34f, -3f, -3f, -3f)
            lineToRelative(-0.17f, 0.01f)
            close()
        }
        }
        return _FilledVisibilityOff!!
    }

private var _OutlinedCloud: ImageVector? = null
val Icons.Outlined.Cloud: ImageVector
    get() {
        _OutlinedCloud?.let { return it }
        _OutlinedCloud = materialIcon(name = "Outlined.Cloud", autoMirror = false) {
        materialPath {
            moveTo(12f, 6f)
            curveToRelative(2.62f, 0f, 4.88f, 1.86f, 5.39f, 4.43f)
            lineToRelative(0.3f, 1.5f)
            lineToRelative(1.53f, 0.11f)
            curveToRelative(1.56f, 0.1f, 2.78f, 1.41f, 2.78f, 2.96f)
            curveToRelative(0f, 1.65f, -1.35f, 3f, -3f, 3f)
            horizontalLineTo(6f)
            curveToRelative(-2.21f, 0f, -4f, -1.79f, -4f, -4f)
            curveToRelative(0f, -2.05f, 1.53f, -3.76f, 3.56f, -3.97f)
            lineToRelative(1.07f, -0.11f)
            lineToRelative(0.5f, -0.95f)
            curveTo(8.08f, 7.14f, 9.94f, 6f, 12f, 6f)
            moveToRelative(0f, -2f)
            curveTo(9.11f, 4f, 6.6f, 5.64f, 5.35f, 8.04f)
            curveTo(2.34f, 8.36f, 0f, 10.91f, 0f, 14f)
            curveToRelative(0f, 3.31f, 2.69f, 6f, 6f, 6f)
            horizontalLineToRelative(13f)
            curveToRelative(2.76f, 0f, 5f, -2.24f, 5f, -5f)
            curveToRelative(0f, -2.64f, -2.05f, -4.78f, -4.65f, -4.96f)
            curveTo(18.67f, 6.59f, 15.64f, 4f, 12f, 4f)
            close()
        }
        }
        return _OutlinedCloud!!
    }

private var _OutlinedCloudOff: ImageVector? = null
val Icons.Outlined.CloudOff: ImageVector
    get() {
        _OutlinedCloudOff?.let { return it }
        _OutlinedCloudOff = materialIcon(name = "Outlined.CloudOff", autoMirror = false) {
        materialPath {
            moveTo(24f, 15f)
            curveToRelative(0f, -2.64f, -2.05f, -4.78f, -4.65f, -4.96f)
            curveTo(18.67f, 6.59f, 15.64f, 4f, 12f, 4f)
            curveToRelative(-1.33f, 0f, -2.57f, 0.36f, -3.65f, 0.97f)
            lineToRelative(1.49f, 1.49f)
            curveTo(10.51f, 6.17f, 11.23f, 6f, 12f, 6f)
            curveToRelative(3.04f, 0f, 5.5f, 2.46f, 5.5f, 5.5f)
            verticalLineToRelative(0.5f)
            horizontalLineTo(19f)
            curveToRelative(1.66f, 0f, 3f, 1.34f, 3f, 3f)
            curveToRelative(0f, 0.99f, -0.48f, 1.85f, -1.21f, 2.4f)
            lineToRelative(1.41f, 1.41f)
            curveToRelative(1.09f, -0.92f, 1.8f, -2.27f, 1.8f, -3.81f)
            close()
            moveTo(4.41f, 3.86f)
            lineTo(3f, 5.27f)
            lineToRelative(2.77f, 2.77f)
            horizontalLineToRelative(-0.42f)
            curveTo(2.34f, 8.36f, 0f, 10.91f, 0f, 14f)
            curveToRelative(0f, 3.31f, 2.69f, 6f, 6f, 6f)
            horizontalLineToRelative(11.73f)
            lineToRelative(2f, 2f)
            lineToRelative(1.41f, -1.41f)
            lineTo(4.41f, 3.86f)
            close()
            moveTo(6f, 18f)
            curveToRelative(-2.21f, 0f, -4f, -1.79f, -4f, -4f)
            reflectiveCurveToRelative(1.79f, -4f, 4f, -4f)
            horizontalLineToRelative(1.73f)
            lineToRelative(8f, 8f)
            horizontalLineTo(6f)
            close()
        }
        }
        return _OutlinedCloudOff!!
    }

private var _FilledAspectRatio: ImageVector? = null
val Icons.Filled.AspectRatio: ImageVector
    get() {
        if (_FilledAspectRatio != null) return _FilledAspectRatio!!
        _FilledAspectRatio = materialIcon(name = "Filled.AspectRatio") {
            materialPath {
                moveTo(19f, 12f)
                horizontalLineToRelative(-2f)
                verticalLineToRelative(3f)
                horizontalLineToRelative(-3f)
                verticalLineToRelative(2f)
                horizontalLineToRelative(5f)
                verticalLineToRelative(-5f)
                close()
                moveTo(7f, 9f)
                horizontalLineToRelative(3f)
                verticalLineTo(7f)
                horizontalLineTo(5f)
                verticalLineToRelative(5f)
                horizontalLineToRelative(2f)
                verticalLineTo(9f)
                close()
                moveTo(21f, 3f)
                horizontalLineTo(3f)
                curveToRelative(-1.1f, 0f, -2f, 0.9f, -2f, 2f)
                verticalLineToRelative(14f)
                curveToRelative(0f, 1.1f, 0.9f, 2f, 2f, 2f)
                horizontalLineToRelative(18f)
                curveToRelative(1.1f, 0f, 2f, -0.9f, 2f, -2f)
                verticalLineTo(5f)
                curveToRelative(0f, -1.1f, -0.9f, -2f, -2f, -2f)
                close()
                moveTo(21f, 19.01f)
                horizontalLineTo(3f)
                verticalLineTo(4.99f)
                horizontalLineToRelative(18f)
                verticalLineToRelative(14.02f)
                close()
            }
        }
        return _FilledAspectRatio!!
    }

private var _FilledTune: ImageVector? = null
val Icons.Filled.Tune: ImageVector
    get() {
        if (_FilledTune != null) return _FilledTune!!
        _FilledTune = materialIcon(name = "Filled.Tune") {
            materialPath {
                moveTo(3f, 17f)
                verticalLineToRelative(2f)
                horizontalLineToRelative(6f)
                verticalLineToRelative(-2f)
                horizontalLineTo(3f)
                close()
                moveTo(3f, 5f)
                verticalLineToRelative(2f)
                horizontalLineToRelative(10f)
                verticalLineTo(5f)
                horizontalLineTo(3f)
                close()
                moveTo(13f, 21f)
                verticalLineToRelative(-2f)
                horizontalLineToRelative(8f)
                verticalLineToRelative(-2f)
                horizontalLineToRelative(-8f)
                verticalLineToRelative(-2f)
                horizontalLineToRelative(-2f)
                verticalLineToRelative(6f)
                horizontalLineToRelative(2f)
                close()
                moveTo(7f, 9f)
                verticalLineToRelative(2f)
                horizontalLineTo(3f)
                verticalLineToRelative(2f)
                horizontalLineToRelative(4f)
                verticalLineToRelative(2f)
                horizontalLineToRelative(2f)
                verticalLineTo(9f)
                horizontalLineTo(7f)
                close()
                moveTo(21f, 13f)
                verticalLineToRelative(-2f)
                horizontalLineTo(11f)
                verticalLineToRelative(2f)
                horizontalLineToRelative(10f)
                close()
                moveTo(15f, 9f)
                horizontalLineToRelative(2f)
                verticalLineTo(7f)
                horizontalLineToRelative(4f)
                verticalLineTo(5f)
                horizontalLineToRelative(-4f)
                verticalLineTo(3f)
                horizontalLineToRelative(-2f)
                verticalLineToRelative(6f)
                close()
            }
        }
        return _FilledTune!!
    }

private var _FilledRotateRight: ImageVector? = null
val Icons.Filled.RotateRight: ImageVector
    get() {
        if (_FilledRotateRight != null) return _FilledRotateRight!!
        _FilledRotateRight = materialIcon(name = "Filled.RotateRight") {
            materialPath {
                moveTo(15.55f, 5.55f)
                lineTo(11f, 1f)
                verticalLineToRelative(3.07f)
                curveTo(7.06f, 4.56f, 4f, 7.92f, 4f, 12f)
                reflectiveCurveToRelative(3.05f, 7.44f, 7f, 7.93f)
                verticalLineToRelative(-2.02f)
                curveToRelative(-2.84f, -0.48f, -5f, -2.94f, -5f, -5.91f)
                reflectiveCurveToRelative(2.16f, -5.43f, 5f, -5.91f)
                verticalLineTo(10f)
                lineToRelative(4.55f, -4.45f)
                close()
                moveTo(19.93f, 11f)
                curveToRelative(-0.17f, -1.39f, -0.72f, -2.73f, -1.62f, -3.89f)
                lineToRelative(-1.42f, 1.42f)
                curveToRelative(0.54f, 0.75f, 0.88f, 1.6f, 1.02f, 2.47f)
                horizontalLineToRelative(2.02f)
                close()
                moveTo(13f, 17.9f)
                verticalLineToRelative(2.02f)
                curveToRelative(1.39f, -0.17f, 2.74f, -0.71f, 3.9f, -1.61f)
                lineToRelative(-1.44f, -1.44f)
                curveToRelative(-0.75f, 0.54f, -1.59f, 0.89f, -2.46f, 1.03f)
                close()
                moveTo(16.89f, 15.48f)
                lineToRelative(1.42f, 1.41f)
                curveToRelative(0.9f, -1.16f, 1.45f, -2.5f, 1.62f, -3.89f)
                horizontalLineToRelative(-2.02f)
                curveToRelative(-0.14f, 0.87f, -0.48f, 1.72f, -1.02f, 2.48f)
                close()
            }
        }
        return _FilledRotateRight!!
    }

private var _FilledScreenRotation: ImageVector? = null
val Icons.Filled.ScreenRotation: ImageVector
    get() {
        if (_FilledScreenRotation != null) return _FilledScreenRotation!!
        _FilledScreenRotation = materialIcon(name = "Filled.ScreenRotation") {
            materialPath {
                moveTo(16.48f, 2.52f)
                curveToRelative(3.27f, 1.55f, 5.61f, 4.72f, 5.97f, 8.48f)
                horizontalLineToRelative(1.5f)
                curveTo(23.44f, 4.84f, 18.29f, 0f, 12f, 0f)
                lineToRelative(-0.66f, 0.03f)
                lineToRelative(3.81f, 3.81f)
                lineToRelative(1.33f, -1.32f)
                close()
                moveTo(10.23f, 1.75f)
                curveToRelative(-0.59f, -0.59f, -1.54f, -0.59f, -2.12f, 0f)
                lineTo(1.75f, 8.11f)
                curveToRelative(-0.59f, 0.59f, -0.59f, 1.54f, 0f, 2.12f)
                lineToRelative(12.02f, 12.02f)
                curveToRelative(0.59f, 0.59f, 1.54f, 0.59f, 2.12f, 0f)
                lineToRelative(6.36f, -6.36f)
                curveToRelative(0.59f, -0.59f, 0.59f, -1.54f, 0f, -2.12f)
                lineTo(10.23f, 1.75f)
                close()
                moveTo(14.83f, 21.19f)
                lineTo(2.81f, 9.17f)
                lineToRelative(6.36f, -6.36f)
                lineToRelative(12.02f, 12.02f)
                lineToRelative(-6.36f, 6.36f)
                close()
                moveTo(7.52f, 21.48f)
                curveTo(4.25f, 19.94f, 1.91f, 16.76f, 1.55f, 13f)
                horizontalLineTo(0.05f)
                curveTo(0.56f, 19.16f, 5.71f, 24f, 12f, 24f)
                lineToRelative(0.66f, -0.03f)
                lineToRelative(-3.81f, -3.81f)
                lineToRelative(-1.33f, 1.32f)
                close()
            }
        }
        return _FilledScreenRotation!!
    }

