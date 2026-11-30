package windows

// iconSizeFor is the icon size to use when the system reports metric (0 if
// it could not): the reported size, or the standard 32 (16 for small) pixels
// scaled to dpi.
func iconSizeFor(metric int, small bool, dpi int) int {
	if metric > 0 {
		return metric
	}
	base := 32
	if small {
		base = 16
	}
	if dpi <= 0 {
		dpi = 96
	}
	return (base*dpi + 48) / 96
}
