function main()
	local total = 0
	for _ = 1, 10 do
		local xs = {}
		for i = 0, 999999 do
			xs[#xs + 1] = i
		end
		for _, x in ipairs(xs) do
			total = total + x % 3
		end
	end
	print(total)
end
