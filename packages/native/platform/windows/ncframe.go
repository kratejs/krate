package windows

// ncTop is the top of the client area after WM_NCCALCSIZE for a custom frame,
// from the proposed window rectangle and the client rectangle the default
// procedure computed. A normal window gets the proposed top back, so the
// caption becomes client area. A maximized window hangs its resize frame over
// the screen edges; the default procedure insets the client area by that
// frame on every side and by the caption as well at the top. Only the frame
// may stay off-screen, so the top inset is the bottom one (the frame alone):
// keeping the default top would leave the system caption above the page.
func ncTop(proposedTop, proposedBottom, defaultBottom int32, maximized bool) int32 {
	if maximized {
		return proposedTop + (proposedBottom - defaultBottom)
	}
	return proposedTop
}
