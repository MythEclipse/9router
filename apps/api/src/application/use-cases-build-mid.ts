import type { Dependencies } from "./dependencies.ts"
import { makeModelCatalogue } from "./models/list-models.ts"
import { makeCustomModels, makeModelAliases } from "./models/manage-aliases.ts"
import { makeModelAvailability } from "./models/manage-availability.ts"
import { makeCatalogueSync, makeModelProbe } from "./models/manage-catalogue-sync.ts"
import { makeBaseUrlValidation, makeDisabledModels } from "./models/manage-disabled-models.ts"
import { makeProviderNodes } from "./models/manage-provider-nodes.ts"
import { makeStudioModels } from "./models/manage-studio-models.ts"
import { makeCheckConnection } from "./providers/check-connection.ts"
import { makeListClientConnections } from "./providers/list-client-connections.ts"
import { makeFreeModels } from "./providers/list-free-models.ts"
import { makeListProviderModels } from "./providers/list-provider-models.ts"
import { makeConnections } from "./providers/manage-connections.ts"
import { makeOverrides } from "./providers/manage-overrides.ts"
import { makeProbeModels } from "./providers/probe-models.ts"
import { makeSuggestModels } from "./providers/suggest-models.ts"
import { makeTestConnections } from "./providers/test-connections.ts"
import { makeValidateCredential } from "./providers/validate-credential.ts"
import { makeWebLogin } from "./providers/web-login.ts"
import type { TunnelStatusCache } from "./tunnel/manage-tunnel.ts"
import type { UseCasesCoreA } from "./use-cases-core-a.ts"
import type { UseCasesCoreB } from "./use-cases-core-b.ts"
import type { UseCasesExtra } from "./use-cases-extra.ts"
export type UseCases = UseCasesCoreA & UseCasesCoreB & UseCasesExtra

/** The combo use-cases share one dependency slice, so it is built once. */
function comboDeps(deps: Dependencies) {
	return {
		combos: deps.combos,
		studios: deps.studios,
		rotation: deps.comboRotation,
		presets: deps.comboPresets,
		strategies: deps.comboStrategies,
	}
}

/**
 * The probe cache, hung off `globalThis` so a Next hot reload reuses it.
 *
 * A module-level object would be re-created on every reload, so the cache would never hit
 * during development and every poll would probe the process again.
 */
function tunnelStatusCache(): TunnelStatusCache {
	const scope = globalThis as { __tunnelStatusCache?: TunnelStatusCache }
	scope.__tunnelStatusCache ??= { value: null, fetchedAt: 0 }
	return scope.__tunnelStatusCache
}

export function buildMidUseCases(deps: Dependencies) {
	return {
		modelAliases: makeModelAliases({
			aliases: deps.modelAliases,
			reconciler: deps.allowedModelReconciler,
		}),
		overrides: makeOverrides({
			read: deps.providerOverrides.read,
			write: deps.providerOverrides.write,
			resolveAlias: deps.providerOverrides.resolveAlias,
			builtinHeaders: deps.providerOverrides.builtinHeaders,
		}),
		probeModels: makeProbeModels({
			connections: deps.connections,
			catalogue: deps.providerCatalogue,
			knownModels: deps.probeTargetsFor,
			aliasOf: deps.providerAliasOf,
			liveModels: deps.fetchConnectionModels,
			probe: deps.probeModel,
			isSerialProbe: deps.isSerialProbe,
		}),
		testConnections: makeTestConnections({
			connections: deps.connections,
			classifiers: deps.batchClassifiers,
			probe: deps.probeConnection,
			now: () => new Date().toISOString(),
		}),
		checkConnection: makeCheckConnection({ probe: deps.probeConnection }),
		listProviderModels: makeListProviderModels({
			connections: deps.connections,
			catalogue: deps.providerCatalogue,
			fetchModels: deps.fetchModels,
			resolveCustom: deps.resolveCustomModels,
		}),
		listClientConnections: makeListClientConnections({
			connections: deps.connections,
			nodes: deps.connectionNodes,
			registry: deps.clientListingRegistry,
			backfill: deps.backfillConnectionEmails,
		}),
		suggestModels: makeSuggestModels({
			catalogue: deps.suggestedCatalogue,
			findSyncable: deps.findSyncableCatalogue,
			readSynced: deps.readSyncedCatalogue,
			refreshSynced: deps.refreshSyncedCatalogue,
			fetchCatalogue: deps.fetchCatalogueUrl,
			armSyncer: deps.armCatalogueSyncer,
			timeoutMs: 12_000,
		}),
		validateCredential: makeValidateCredential({
			send: deps.sendProbe,
			findNode: async (provider) => deps.connectionNodes.find(provider),
			defaultModel: deps.defaultModelOf,
			providerConfig: deps.providerEntry,
			aiProvider: deps.aiProviderEntry,
			normalizeProviderId: (provider) => deps.normalizeProviderId(provider),
			isOpenAICompatible: (provider) => deps.providerCatalogue.isOpenAICompatible(provider),
			isAnthropicCompatible: (provider) => deps.providerCatalogue.isAnthropicCompatible(provider),
			isCustomEmbedding: (provider) => deps.providerCatalogue.isCustomEmbedding(provider),
			probeAws: deps.probeAwsCredentials,
			probeQoder: deps.probeQoderCredentials,
			probeNous: deps.probeNousKey,
			ollamaLocalHost: deps.ollamaLocalHost,
			tokenplanBaseUrl: deps.tokenplanBaseUrl,
			commandCodeBody: deps.commandCodeBody,
			commandCodeHeaders: deps.commandCodeHeaders,
			deepaiCodeHeaders: deps.deepaiCodeHeaders,
			randomId: () => deps.randomId(),
		}),
		webLogin: makeWebLogin({
			...deps.webLogin,
			connections: deps.connections,
			providerLabel: (provider) => deps.providerCatalogue.label(provider),
		}),
		freeModels: makeFreeModels({
			fetchCatalogue: deps.fetchKiloCatalogue,
			cache: deps.freeModelCache,
			now: () => Date.now(),
		}),
		connections: makeConnections({
			connections: deps.connections,
			nodes: deps.connectionNodes,
			pools: deps.proxyPools,
			catalogue: deps.providerCatalogue,
			normalizeProviderId: deps.normalizeProviderId,
			normalizeProviderSpecificData: deps.normalizeProviderSpecificData,
			toResponse: deps.connectionResponse,
		}),
		customModels: makeCustomModels({
			models: deps.customModels,
			reconciler: deps.allowedModelReconciler,
			capabilityKeys: deps.modelCatalogue.capabilityKeys(),
			knownTransport: deps.knownSttTransport,
		}),
		disabledModels: makeDisabledModels({ disabled: deps.disabledModels }),
		studioModels: makeStudioModels({
			studios: deps.studioModels,
			combos: deps.comboReader,
			nodes: deps.nodePrefixes,
			reconciler: deps.allowedModelReconciler,
			resolveProviderAlias: deps.resolveProviderAlias,
			findCycle: deps.findStudioCycle,
		}),
		providerNodes: makeProviderNodes({
			nodes: deps.providerNodes,
			connections: deps.providerConnections,
			normalizeLogo: (value) => deps.modelCatalogue.normalizeLogo(value),
			generateId: () => deps.modelCatalogue.generateId(),
			prefixes: {
				openaiCompatible: "openai-compatible-",
				anthropicCompatible: "anthropic-compatible-",
				customEmbedding: "custom-embedding-",
			},
		}),
		modelCatalogue: makeModelCatalogue({
			catalogue: deps.modelCatalogue,
			aliases: deps.modelAliases,
			customModels: deps.customModels,
			studios: deps.studioModels,
			combos: deps.comboReader,
			disabledModels: deps.disabledModels,
			plugins: deps.pluginSettings,
		}),
		modelAvailability: makeModelAvailability({
			connections: deps.providerConnections,
			now: deps.now,
		}),
		catalogueSync: makeCatalogueSync({ sync: deps.catalogueSync }),
		modelProbe: makeModelProbe({ probe: deps.modelProbe }),
		baseUrlValidation: makeBaseUrlValidation({
			catalogue: deps.modelCatalogue,
			probeBaseUrl: (input) => deps.probeBaseUrl(input),
		}),
	}
}
