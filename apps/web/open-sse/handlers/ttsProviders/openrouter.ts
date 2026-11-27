// OpenRouter TTS - via chat completions + audio modality (SSE stream)
import { PROVIDER_MEDIA } from "../../providers/index.ts"

const TTS_CFG = PROVIDER_MEDIA["openrouter"]?.ttsConfig || {}

const Openrouter = {
	async synthesize(text, model, credentials) {
		if (!credentials?.apiKey) throw new Error("No OpenRouter API key configured")

		// model format: "tts-model/voice" e.g. "openai/gpt-4o-mini-tts/alloy"
		let ttsModel = TTS_CFG.defaultModel
		let voice = "alloy"
		if (model && model.includes("/")) {
			const lastSlash = model.lastIndexOf("/")
			const maybVoice = model.slice(lastSlash + 1)
			const maybeModel = model.slice(0, lastSlash)
			if (maybeModel.includes("/")) {
				ttsModel = maybeModel
				voice = maybVoice
			} else {
				voice = model
			}
		} else if (model) {
			voice = model
		}

		const res = await fetch(TTS_CFG.baseUrl, {
			method: "POST",
			headers: {
				"Content-Type": "application/json",
				Authorization: `Bearer ${credentials.apiKey}`,
				...((TTS_CFG.headers || {}) as Record<string, string>),
			},
			body: JSON.stringify({
				model: ttsModel,
				modalities: ["text", "audio"],
				audio: { voice, format: "wav" },
				stream: true,
				messages: [{ role: "user", content: text }],
			}),
		})

		if (!res.ok) {
			const err = await res.json().catch(() => ({}))
			throw new Error(err?.error?.message || `OpenRouter TTS failed: ${res.status}`)
		}

		// Parse SSE stream, accumulate base64 audio chunks
		if (!res.body) throw new Error("OpenRouter TTS returned an empty body")
		const chunks: string[] = []
		const reader = res.body.getReader()
		const decoder = new TextDecoder()
		let buffer = ""

		const processLine = (rawLine: string) => {
			const line = rawLine.trim()
			if (!line.startsWith("data:")) return
			const payload = line.slice(5).trim()
			if (!payload || payload === "[DONE]") return
			try {
				const json = JSON.parse(payload)
				const audioData = json.choices?.[0]?.delta?.audio?.data
				if (audioData) chunks.push(audioData)
			} catch {}
		}

		try {
			while (true) {
				const { done, value } = await reader.read()
				if (done) break
				buffer += decoder.decode(value, { stream: true })
				const lines = buffer.split("\n")
				buffer = lines.pop() || ""
				for (const line of lines) {
					processLine(line)
				}
			}
			buffer += decoder.decode()
			if (buffer.trim()) processLine(buffer)
		} finally {
			await reader.cancel().catch(() => {})
		}

		if (chunks.length === 0) throw new Error("OpenRouter TTS returned no audio data")
		return { base64: chunks.join(""), format: "wav" }
	},
}

export default Openrouter
