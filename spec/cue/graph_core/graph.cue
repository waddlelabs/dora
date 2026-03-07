package graph_core

#Node: {
	id: string
	name?: string
	description?: string
    ...
}

#Edge: {
	source: #Node.id
	target: #Node.id
	name?: string
	description?: string
	...
}

#Graph: {
	nodes: [#Node]
	edges: [#Edge]
	...
}
