/** Pair id-less Gemini calls/results in document order, including parallel calls of one tool. */
export function createGeminiToolIds(contents) {
	const used = new Set<string>()
	for (const content of contents || []) {
		for (const part of content?.parts || []) {
			if (part?.functionCall?.id) used.add(part.functionCall.id)
			if (part?.functionResponse?.id) used.add(part.functionResponse.id)
		}
	}
	const pending = new Map<string, string[]>()
	return {
		call(call) {
			let id = call.id
			if (!id) {
				const base = `call_${call.name}`
				id = base
				let n = 2
				while (used.has(id)) id = `${base}_${n++}`
				used.add(id)
			}
			const queue = pending.get(call.name) || []
			queue.push(id)
			pending.set(call.name, queue)
			return id
		},
		response(response) {
			const queue = pending.get(response.name)
			if (response.id) {
				const index = queue?.indexOf(response.id) ?? -1
				if (index >= 0) queue.splice(index, 1)
				return response.id
			}
			return queue?.shift() || `call_${response.name}`
		},
	}
}
