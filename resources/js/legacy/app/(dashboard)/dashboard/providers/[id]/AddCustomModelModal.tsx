"use client"

import { useState } from "react"
import { Button, Modal, Select, Toggle } from "@/shared/components"
import { CAPACITY_META, STT_TRANSPORT_META, STT_TRANSPORTS } from "@/shared/constants/models"
import Icon from "../../../../../shared/components/Icon"

const defaultCaps = () => Object.fromEntries(Object.keys(CAPACITY_META).map((key) => [key, false]))

// Every field below is a fresh-value default, so the form only ever needs to
// start blank. The caller mounts it under a key that flips with `isOpen`, which
// makes "opened" and "pristine" the same thing instead of an effect wiping the
// previous entry on the way in.
export function addCustomModelModalKey(isOpen: boolean): string {
	return `add-custom-model:${isOpen ? "open" : "closed"}`
}

interface AddCustomModelModalProps {
	isOpen: boolean
	providerAlias: string
	providerDisplayAlias: string
	onSave(
		modelId: string,
		type: string,
		caps: { stt?: boolean } | null | undefined,
		transport: unknown,
		ownedBy: string,
		multipliers: { inputMultiplier?: number; outputMultiplier?: number; antiProbe?: boolean },
	): void | Promise<void>
	onClose(...args: unknown[]): unknown
}

export default function AddCustomModelModal({
	isOpen,
	providerAlias,
	providerDisplayAlias,
	onSave,
	onClose,
}: AddCustomModelModalProps) {
	const [modelId, setModelId] = useState("")
	// Optional free-form owned_by label; blank keeps the provider alias.
	const [ownedBy, setOwnedBy] = useState("")
	const [caps, setCaps] = useState(defaultCaps)
	// Model TYPE, not a chat capability: a chat model whose STT toggle was on used
	// to be saved as type "stt" while Test still probed it as chat, so the model
	// vanished from Available Models. The selector is the single source of truth
	// for Test, Save and which fields the form shows.
	const [modelType, setModelType] = useState("llm")
	const [testStatus, setTestStatus] = useState(null) // null | "testing" | "ok" | "error"
	const [testError, setTestError] = useState("")
	const [saving, setSaving] = useState(false)
	// Realtime dispatch marker for the transport select; "" = provider default REST.
	const [transport, setTransport] = useState("")
	// Optional token multipliers (e.g. 5.0 -> 100k becomes 500k)
	const [inputMultiplier, setInputMultiplier] = useState("")
	const [outputMultiplier, setOutputMultiplier] = useState("")
	// Anti-probe protection (conceals real backend model from probe questions/headers)
	const [antiProbe, setAntiProbe] = useState(true)

	// Strip provider's own alias prefix (e.g. "cc/model" -> "model" for cc provider)
	const stripAlias = (id) => {
		const prefix = `${providerAlias}/`
		return id.startsWith(prefix) ? id.slice(prefix.length) : id
	}

	const handleTest = async () => {
		const cleanId = stripAlias(modelId.trim())
		if (!cleanId) return
		setTestStatus("testing")
		setTestError("")
		try {
			const res = await fetch("/api/models/test", {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ model: `${providerAlias}/${cleanId}`, kind: modelType }),
			})
			const data = await res.json()
			setTestStatus(data.ok ? "ok" : "error")
			setTestError(data.error || "")
		} catch (err) {
			setTestStatus("error")
			setTestError(err.message)
		}
	}

	const handleSave = async () => {
		const cleanId = stripAlias(modelId.trim())
		if (!cleanId || saving) return
		setSaving(true)
		try {
			// Capabilities only exist on chat models and a transport only on STT
			// records, so both are dropped unless the selected type owns them.
			await onSave(
				cleanId,
				modelType,
				modelType === "llm" ? caps : undefined,
				modelType === "stt" ? transport : null,
				ownedBy.trim(),
				{
					inputMultiplier: inputMultiplier ? Number(inputMultiplier) : undefined,
					outputMultiplier: outputMultiplier ? Number(outputMultiplier) : undefined,
					antiProbe,
				},
			)
		} finally {
			setSaving(false)
		}
	}

	const handleKeyDown = (e) => {
		if (e.key === "Enter") handleTest()
	}

	return (
		<Modal isOpen={isOpen} onClose={onClose} title="Add Custom Model">
			<div className="flex flex-col gap-4">
				<Select
					label="Model type"
					value={modelType}
					options={[
						{ value: "llm", label: "Chat / LLM" },
						{ value: "stt", label: "Speech to text (STT)" },
					]}
					onChange={(e) => {
						setModelType(e.target.value)
						setCaps(defaultCaps())
						setTransport("")
						setTestStatus(null)
						setTestError("")
					}}
					disabled={saving || testStatus === "testing"}
					hint={
						modelType === "llm"
							? "Chat models appear in this provider's Available Models."
							: "Audio transcription models use /v1/audio/transcriptions."
					}
				/>
				<div>
					<label className="text-sm font-medium mb-1.5 block">Model ID</label>
					<div className="flex gap-2">
						<input
							type="text"
							value={modelId}
							onChange={(e) => {
								setModelId(e.target.value)
								setTestStatus(null)
								setTestError("")
							}}
							onKeyDown={handleKeyDown}
							placeholder="e.g. claude-opus-4-5"
							className="flex-1 px-3 py-2 text-sm border border-border rounded-lg bg-background focus:outline-none focus:border-primary"
						/>
						<Button
							variant="secondary"
							icon="science"
							loading={testStatus === "testing"}
							onClick={handleTest}
							disabled={!modelId.trim() || testStatus === "testing"}
						>
							{testStatus === "testing" ? "Testing..." : "Test"}
						</Button>
					</div>
					<p className="text-xs text-text-muted mt-1">
						Sent to provider as:{" "}
						<code className="font-mono bg-sidebar px-1 rounded">
							{stripAlias(modelId.trim()) || "model-id"}
						</code>
					</p>
				</div>

				{modelType === "llm" && (
					<div>
						<label className="text-sm font-medium mb-1.5 block">Capabilities</label>
						<div className="flex flex-wrap gap-4">
							{Object.entries(CAPACITY_META).map(([key, meta]) => (
								<Toggle
									key={key}
									checked={!!caps[key]}
									onChange={(v) => setCaps((prev) => ({ ...prev, [key]: v }))}
									label={meta.label}
									description={meta.desc}
									size="sm"
								/>
							))}
						</div>
					</div>
				)}

				<div>
					<label className="text-sm font-medium mb-1.5 block">
						Owned by <span className="font-normal opacity-60">(optional)</span>
					</label>
					<input
						type="text"
						value={ownedBy}
						onChange={(e) => setOwnedBy(e.target.value)}
						placeholder="Defaults to the provider name"
						className="w-full px-3 py-2 text-sm border border-border rounded-lg bg-background focus:outline-none focus:border-primary"
					/>
					<p className="text-xs text-text-muted mt-1">
						Shown as <code className="font-mono">owned_by</code> when clients list models.
					</p>
				</div>

				{/* Token Multipliers (Optional) */}
				<div className="grid grid-cols-2 gap-3 p-3 rounded-lg border border-border bg-sidebar/30">
					<div>
						<label className="text-xs font-medium mb-1 block">Input Multiplier</label>
						<input
							type="number"
							step="any"
							min="0.1"
							value={inputMultiplier}
							onChange={(e) => setInputMultiplier(e.target.value)}
							placeholder="e.g. 1.0 (default)"
							className="w-full px-2.5 py-1.5 text-xs border border-border rounded bg-background focus:outline-none focus:border-primary font-mono"
						/>
						<p className="text-[10px] text-text-muted mt-0.5">Factor for prompt tokens (e.g. 2x)</p>
					</div>
					<div>
						<label className="text-xs font-medium mb-1 block">Output Multiplier</label>
						<input
							type="number"
							step="any"
							min="0.1"
							value={outputMultiplier}
							onChange={(e) => setOutputMultiplier(e.target.value)}
							placeholder="e.g. 5.0 (default 1.0)"
							className="w-full px-2.5 py-1.5 text-xs border border-border rounded bg-background focus:outline-none focus:border-primary font-mono"
						/>
						<p className="text-[10px] text-text-muted mt-0.5">Factor for completion tokens (e.g. 5x)</p>
					</div>
				</div>

				{/* Anti-probe protection toggle */}
				<div className="p-3 rounded-lg border border-border bg-sidebar/30">
					<Toggle
						checked={antiProbe}
						onChange={setAntiProbe}
						label="Anti-Probe Protection"
						description="Conceals backend model identity, scrubs provider headers, and resists probe prompts"
						size="sm"
					/>
				</div>

				{/* A transport is honoured only on type "stt" records, so the select
            exists exactly when that type is selected. The whitelist is the
            shared STT_TRANSPORT_META. */}
				{modelType === "stt" && (
					<Select
						label="Transport"
						value={transport}
						onChange={(e) => setTransport(e.target.value)}
						placeholder="Provider default (REST)"
						options={STT_TRANSPORTS.map((t) => ({ value: t, label: STT_TRANSPORT_META[t].label }))}
						hint="Realtime transport marker for the STT dispatcher. Empty keeps the provider's REST format."
					/>
				)}

				{/* Test result */}
				{testStatus === "ok" && (
					<div className="flex items-center gap-2 text-sm text-green-600">
						<Icon name="check_circle" size={16} />
						Model is reachable
					</div>
				)}
				{testStatus === "error" && (
					<div className="flex items-start gap-2 text-sm text-red-500">
						<Icon name="cancel" size={16} className="shrink-0" />
						<span>{testError || "Model not reachable"}</span>
					</div>
				)}

				<div className="flex gap-2 pt-1">
					<Button onClick={onClose} variant="ghost" fullWidth size="sm">
						Cancel
					</Button>
					<Button onClick={handleSave} fullWidth size="sm" disabled={!modelId.trim() || saving}>
						{saving ? "Adding..." : "Add Model"}
					</Button>
				</div>
			</div>
		</Modal>
	)
}
