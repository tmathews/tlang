func draw_panel(p panel) {
	push_clip(p.rect)
	defer pop_clip()
	defer g.alpha = saved
	defer log << "closed"
	defer {
		pop_transform()
		if p.dirty {
			redraw(p)
		}
	}
}
