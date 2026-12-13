extern func texture_load(path str)   task   sprite
extern func save_write(data str) task
sig loading {
	tex task sprite
	queue [ task sprite ]
	save task
}
func f(l loading) {
	if ready  l.tex&&!ready l.save { use( get l.tex ) }
	get   l.save
	const n = #get l.lists
	const first = ( get l.lists )[ 0 ]
}
