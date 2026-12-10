# Conversion audit — 2026-12-04

The audit covers the request translators, streaming response registry, and non-streaming response bridge. It fixes reproducible protocol and data-loss bugs without contacting paid provider APIs.

## Changes

| Area                            | Fix                                                                                                                                                                                  |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Gemini and Antigravity requests | Pair id-less tool calls/results by occurrence. Parallel calls of the same tool get distinct IDs; explicit IDs remain paired.                                                         |
| Tool results                    | Preserve `false`, `0`, empty strings and `null`. Remove double wrapping of JSON tool results on the OpenAI → Gemini leg.                                                             |
| Gemini requests                 | Default omitted content roles to user; separate thoughts from visible content; retain image arrays beside tool calls.                                                                |
| Tool schemas                    | Share the existing Proto3 schema normalization between Gemini and Antigravity; accept `parametersJsonSchema`.                                                                        |
| Request settings                | Preserve stop sequences, nucleus sampling, completion limits, tool choices, and Anthropic parallel-tool controls where supported. Gemini retains every system/developer instruction. |
| Gemini tool selection           | Forward explicit tool choices through Cloud Code envelopes; sanitize selected tool names like their declarations.                                                                    |
| Anthropic images                | Preserve URL image sources when converting to OpenAI.                                                                                                                                |
| Gemini client responses         | Register the missing OpenAI → Gemini/CLI/Vertex response paths. Keep Antigravity's response envelope separate.                                                                       |
| Streaming tools                 | Preserve tool IDs and fragmented arguments in Gemini output. Flush buffered calls at EOF once.                                                                                       |
| Streaming boundaries            | Deliver EOF to the destination translator on double-hop routes even when the provider translator returns no chunks.                                                                  |
| Streaming metadata/images       | Preserve trailing usage-only frames and signed inline images. Separate visible output tokens from Gemini thought tokens.                                                             |
| Non-streaming responses         | Convert through OpenAI to the requested client shape, including Anthropic ↔ Gemini and provider responses → Responses API.                                                           |
| Stop reasons and refusals       | Use shared stop-reason mappings; map Gemini prompt blocks with no candidates to `content_filter`.                                                                                    |
| Usage and text                  | Count Anthropic cache reads/writes in prompt tokens. Preserve literal Markdown response text.                                                                                        |
| Type compatibility              | Align two stream type annotations with Node/Bun declarations so web and API typechecks agree.                                                                                        |

## Verification

`tests/unit/conversion-audit-regression.test.ts` adds 60 cases for these failures and the streaming format matrix. Against the original implementation, 46 fail and 14 pass. The original related suite contained 177 files and 1,570 passing tests, including Kiro, Cursor, Ollama, CommandCode, Responses API, and web-provider bridges.

Final verification: 794 test files passed and 2 skipped; 9,100 tests passed and 3 skipped. Web and API typechecks passed. The Biome baseline reported no regression. The production build and standalone packaging checks passed. Next.js initially interrupted the build with its configured upgrade notice; retrying the same command succeeded.

## Limits

These checks use fixtures and mocked transports. They establish local conversion behavior, not live compatibility with every provider version, account, or model. Existing single-candidate response handling remains; arbitrary candidate fan-out and provider-specific capabilities have not been added. A destination API can only represent features it supports.
