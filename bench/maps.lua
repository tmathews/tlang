function main()
	local m = {}
	for i = 0, 3999999 do
		m[i % 50000] = i
	end
	local hits = 0
	for i = 0, 11999999 do
		local v = m[i]
		if v then
			hits = hits + v
		end
	end
	print(hits)
end
