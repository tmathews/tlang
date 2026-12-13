function main()
	local s, k = 0.0, 0
	for i = 0, 20000000 - 1 do
		s = s + i * 0.5
		k = k + i % 7
	end
	print(math.floor(s) % 1000000 .. " " .. k)
end
