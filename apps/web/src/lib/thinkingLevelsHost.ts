/**
 * Server-side resolver for a model's selectable thinking levels.
 *
 * `thinkingLevels.ts` derives levels from hand-written tables, and it is bundled into the
 * browser (the dashboard imports it), so it cannot read files itself. This module is the server
 * half: it reads the provider's own published contract — CodeBuddy ships
 * `reasoning.supportedEfforts` per model in its product config — installs it with
 * `setThinkingContracts`, and then asks `getThinkingLevels` for the answer.
 *
 * That contract is the authority because the tables had drifted from it: measured 2026-12-08 on
 * 11 of 16 models, `glm-5.2` offered minimal/low/medium that the gateway clamps away, and
 * `hy4-preview` offered five levels where CodeBuddy declares exactly one. A level the gateway
 * will clamp is worse than a level it does not offer, because the request silently changes.
 *
 * The dashboard cannot read files, so it receives the same answer as `thinking_levels` on its
 * catalogue rows — see `GET /api/providers/[id]/models` and `GET /v1/models`.
 */
import {
	bareCodebuddyModelId,
	readCodebuddyThinkingDeclarations,
} from "9router-api/domain/codebuddy-thinking"
import { getThinkingLevels, setThinkingContracts } from "open-sse/providers/thinkingLevels"

/** Providers whose thinking contract comes from their own product config. */
const CODEBUDDY_PROVIDER_IDS = ["codebuddy-cn", "codebuddy-intl", "cbai", "cbcn"] as const

/**
 * Install the published contracts, then resolve one model's levels.
 *
 * Installing on every call rather than once at startup keeps this correct when the vendor file
 * changes underneath a running server (an upgrade, or a different `ACC_PRODUCT_CONFIG_PATH`):
 * the read is the source of truth each time, not a snapshot taken at boot. The read itself is a
 * small file, and this runs per catalogue request, not per chat turn.
 */
export function resolveThinkingLevels(provider: string, model: string) {
	const declarations = readCodebuddyThinkingDeclarations()
	if (declarations) {
		// The installed map is keyed by bare id, which is what getThinkingLevels looks up. The
		// provider allowlist keeps these contracts from leaking onto another provider that
		// happens to serve a model with the same id.
		setThinkingContracts(
			new Map(
				[...declarations].map(([id, declaration]) => [
					id,
					{
						supportedEfforts: declaration.supportedEfforts,
						canDisableThinking: declaration.canDisableThinking,
						fixedEffort: declaration.fixedEffort,
					},
				]),
			),
			CODEBUDDY_PROVIDER_IDS,
		)
	}
	return getThinkingLevels(provider, model)
}

export { bareCodebuddyModelId }
