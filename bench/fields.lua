local function step(p, dt)
	p.vel.y = p.vel.y - 9.8 * dt
	p.pos.x = p.pos.x + p.vel.x * dt
	p.pos.y = p.pos.y + p.vel.y * dt
end

function main()
	local ps = {}
	for i = 0, 999 do
		ps[#ps + 1] = { pos = { x = 0.0, y = 0.0 }, vel = { x = i + 0.0, y = 0.0 } }
	end
	for _ = 1, 2000 do
		for _, p in ipairs(ps) do
			step(p, 0.016)
		end
	end
	print(math.floor(ps[11].pos.x * 1000.0))
end
