# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/),
and this project adheres to [Semantic Versioning](https://semver.org/).


## [4.6.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.6.0...v4.6.1) (2027-01-02)


### Documentation

* **benchmarks:** publish DeepSeek V4.1 Flash trace-mcp 4.6.0 cohort ([#2281](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2281)) ([2a54f3f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2a54f3fcc90e8770dee26cd817155b278a1e4009))


### Tests

* retry hook stats cleanup on macOS race ([#2279](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2279)) ([0452250](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0452250f27eb460800e0c10a02b834d243a9a48a))

## [4.6.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.5.0...v4.6.0) (2026-12-29)


### Features

* **benchmarks:** add DeepSeek V4.1 Flash Nokia harness and cohort dataset ([#2270](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2270)) ([2727062](https://github.com/nikolai-vysotskyi/trace-mcp/commit/27270628f789462755f39c4b845f925f873fdcb9))
* **cli:** add offline demo and agent contract docs ([#2273](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2273)) ([dc48008](https://github.com/nikolai-vysotskyi/trace-mcp/commit/dc480086dd318c01931325fd4867650058c9bab2))
* **oneshot:** contract-led parallel file generation with 504 fallback ([#2268](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2268)) ([e3c8194](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e3c8194d54ff787cff1c876d29ee47c7e7b23681))
* **oneshot:** sanitize CLI env, preflight claude auth, classify failures ([#2272](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2272)) ([aa93146](https://github.com/nikolai-vysotskyi/trace-mcp/commit/aa93146415f42583c9a4e401944e3525c5519687))
* **oneshot:** scan pack content for secrets and harden check env/logs ([#2275](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2275)) ([b0f20e8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b0f20e8c9c57f05db3924727bb54ec552770ce58))
* **oneshot:** stream model responses and emit heartbeats ([#2266](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2266)) ([db00595](https://github.com/nikolai-vysotskyi/trace-mcp/commit/db0059548c88ee6adf967eaeae1117ffa4283840))
* **verification:** protect check definitions from delegated patches ([#2276](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2276)) ([97393e5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/97393e5ede7a474b0f03183e6929d467794886fd))
* **verification:** unjudged infra failures, zero-test gate, and oneshot retry dedup ([#2274](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2274)) ([e6969b5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e6969b5a80399ae8097909fcc2642b9ee6bdf04c))


### Bug Fixes

* **oneshot:** make temp-dir cleanup best-effort on Windows ([#2278](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2278)) ([c2b788f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c2b788f738d814fe883e6beea9a6a2733ef9af25))


### Documentation

* **benchmarks:** publish split-files max/with DeepSeek result ([#2271](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2271)) ([16b86ee](https://github.com/nikolai-vysotskyi/trace-mcp/commit/16b86ee91a814de737fdc66186aab63480f63a59))
* **homepage:** simplify Nokia effort block and add DeepSeek results ([#2269](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2269)) ([3e2dc83](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3e2dc835fe69f91a7601f438097784cd6dc2c588))

## [4.5.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.4.2...v4.5.0) (2026-12-28)


### Features

* **docs:** add DeepSeek reasoning-effort benchmark to homepage ([#2265](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2265)) ([3185774](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3185774049f58d6411ba1907b23445c7a4e1ff2e))
* **docs:** redesign homepage around measured token savings ([#2263](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2263)) ([83bd50f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/83bd50f23e229351b1c765070d87dc5924a15e1f))

## [4.4.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.4.1...v4.4.2) (2026-12-28)


### Bug Fixes

* **oneshot:** verify edits with real tests and pack the code tasks name ([#2260](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2260)) ([ae7f4e3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/ae7f4e3d1795fa4364659035d99c46a85becd846))


### Tests

* **verification:** make Python venv fixtures Windows-compatible ([#2262](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2262)) ([e6c89c0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e6c89c06bd851ef85eb4e701d49a335822f432be))

## [4.4.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.4.0...v4.4.1) (2026-12-28)


### Bug Fixes

* **app:** prevent assistant connection timeouts and clarify restart steps ([#2256](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2256)) ([4ef6cf5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4ef6cf56c839501b9112da2f2f18a45469a0889c))
* **oneshot:** catch silent, blank and overlapping pages, and stop losing files the model did return ([#2258](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2258)) ([7d460de](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7d460dedf16b3c778eb8e67fd6a8969a57fa52f5))


### Tests

* **bench:** measure oneshot against Claude Code alone on public repos ([#2257](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2257)) ([660ff6e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/660ff6e2885837e46199ba4cb683a2b286854593))

## [4.4.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.3.0...v4.4.0) (2026-12-28)


### Features

* **benchmarks:** add a reproducible harness for the model benchmarks ([#2253](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2253)) ([20a781e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/20a781edc545ba7f43051680eb7a5a73850742a6))
* **oneshot:** check page layout in a browser and repair failed pages instead of rewriting them ([#2245](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2245)) ([fa2380c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/fa2380c3eadc1864df0b01c140d8307fb9ab3224))
* **verification:** run a new page's scripts and reject errors at load ([#2240](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2240)) ([bef1a0a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/bef1a0a78006d61e884585e0c75d56170e3d79a9))


### Bug Fixes

* **daemon:** reap sessions of stdio proxies that were killed ([#2244](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2244)) ([ecf9967](https://github.com/nikolai-vysotskyi/trace-mcp/commit/ecf9967d0e06fd35a1b91a237f12283b04aa1acb))
* **init:** stop framework presets from hiding source files ([#2252](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2252)) ([1d98853](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1d9885362e76033be3d16163071c7bf88600ae1e))
* **pack:** stop the pack flow from blocking agents, and measure it on public repos ([#2254](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2254)) ([7927dcf](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7927dcfaea022b3f2490ffb699830bc8f16d396b))


### Performance

* **oneshot:** send less Codex context in one-shot calls ([#2255](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2255)) ([e868dfd](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e868dfd79a11b5d807f951ae9c10b25ee21c5b1b))


### Documentation

* state the tweakcc version init actually runs (4.4.0) ([#2243](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2243)) ([cac973b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cac973b9ae664a2dec05d96f016bb93b47a7eca7))


### Chores

* **deps:** combine pending dependency and action updates ([#2232](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2232)) ([b2af32d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b2af32d459674764f23cbf32d69f5d240344d744))

## [4.3.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.2.1...v4.3.0) (2026-12-27)


### Features

* **docs:** compare seven models by reasoning effort on the homepage ([#2239](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2239)) ([9c31d13](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9c31d13ebab36660d821605ce5df796f1e61e8e7))

## [4.2.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.2.0...v4.2.1) (2026-12-27)


### Bug Fixes

* **proxy:** release the daemon session when stdio serve is signalled ([#2235](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2235)) ([89148c1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/89148c155ffcdac2c947e8cf6106d0f3a832817d))
* **verification:** reject generated web apps with no page or unusable focused buttons ([#2236](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2236)) ([c80d8b3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c80d8b35b82ef21f689e85103bcc91bb76d93691))


### Performance

* **verify:** copy only edited files for PHP-lint-only verify_patch ([#2233](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2233)) ([23cb2c8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/23cb2c88ed38392c823a063f0cd0f624ea614158))


### Documentation

* add the qwen4 xhigh pair to the effort comparison ([#2238](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2238)) ([c9f1c60](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c9f1c600e22cc1eef9f230f06879a8e6ecf810fe))
* publish the Nokia reasoning-effort run data and demos ([#2231](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2231)) ([71b83ce](https://github.com/nikolai-vysotskyi/trace-mcp/commit/71b83cef593617dcceafa7ce62dcd036c0b78d59))
* **readme:** add effort comparison image and automatic routing ([#2230](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2230)) ([f15cea7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f15cea762d5a041c1644b945cd7ba072253edb14))
* **site:** add an interactive effort comparison page ([#2234](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2234)) ([a43e6ff](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a43e6ff8262d266a06aadb7e8b61486f8403db50))

## [4.2.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.1.0...v4.2.0) (2026-12-27)


### Features

* **oneshot:** decide automatically when a task goes to one-shot ([#2229](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2229)) ([63c49d9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/63c49d9210fa694a7dd13baeb9a909e67504441d))


### Bug Fixes

* isolate daemon lifecycle from the user service ([#2228](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2228)) ([0e9366d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0e9366deb0a8551d14bccc49194a6d6ce933c525))
* negotiate Streamable HTTP across Rust and Node ([#2226](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2226)) ([09547b4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/09547b4a81fcdb2d9f8957d17c5c894dc0a756aa))
* publish to the MCP Registry and skip missing startup projects ([#2227](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2227)) ([76371fa](https://github.com/nikolai-vysotskyi/trace-mcp/commit/76371faa738ba5c365cf8fec19dcc0d70c0ae918))


### Documentation

* add ways to contribute and support trace-mcp ([#2225](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2225)) ([810056e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/810056e4be39a03d7ca8a0c8a297196b86a8c4c0))
* **benchmarks:** regenerate the with-trace-mcp Nokia demos on 4.1.0 ([#2222](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2222)) ([e0b1d16](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e0b1d16ad87a3038db3cedca1b934212c3087fe3))
* **oneshot:** lead with the 4.1.0 workflow and benchmarks ([#2224](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2224)) ([32a7147](https://github.com/nikolai-vysotskyi/trace-mcp/commit/32a7147b1833eef7393999cf59c149e450c0c13d))

## [4.1.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v4.0.0...v4.1.0) (2026-12-27)


### Features

* **oneshot:** make new pages look designed, not just complete ([#2220](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2220)) ([e90445d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e90445ddf731eab0839b5e789ff0a261e108407c))
* **oneshot:** run through claude or codex CLI and let the agent delegate edits ([#2219](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2219)) ([86c28d0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/86c28d0a8bf26ed6aac6bc29e77a57ec4608b433))


### Bug Fixes

* **release:** unpin 4.0.0 and mark recovered releases latest ([#2221](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2221)) ([1930246](https://github.com/nikolai-vysotskyi/trace-mcp/commit/19302466f113dab20b9d08b510b0801106f3f033))
* **subproject:** attribute explicit fetch methods to the right endpoint ([#2218](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2218)) ([8636ba7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8636ba78e71cd49e1b8d3e319f62bb4a9320d3e9))
* unblock Windows build and v4.0.0 release recovery ([#2215](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2215)) ([a2cbab4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a2cbab4b33ff854aa5cdfeffad02efcd537ad80e))


### Documentation

* **benchmarks:** select the model for the Nokia comparison ([#2217](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2217)) ([5069d8e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5069d8e3323846c85f384e60d97872fa5e04735e))

## [4.0.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.48.1...v4.0.0) (2026-12-26)


### Features

* **analytics:** per-session quality and token-savings ledger ([#2089](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2089)) ([d35ae52](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d35ae528dfc946aa605b7bd88c2eeb955f6f4576))
* **app:** clearer Settings list and visual Benchmark Lab results ([#2179](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2179)) ([77d6d3f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/77d6d3ff752266b33a27c3fa0e5c5efa4cfac055))
* **app:** clearer settings, savings metrics and simple graphs ([#2161](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2161)) ([2e14bb7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2e14bb78e3770e9215b5b4e2733461233150f876))
* **app:** quality and context visibility dashboard ([#2098](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2098)) ([68f4250](https://github.com/nikolai-vysotskyi/trace-mcp/commit/68f425026696c30d831a301e1a0bcc8133e7ea5d))
* **app:** resize workspace table columns and compact KPI tiles ([#2186](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2186)) ([446cdd2](https://github.com/nikolai-vysotskyi/trace-mcp/commit/446cdd2f712dd2fdf36e02d8754ec7dc1d4d40a4))
* **benchmarks:** add oneshot runner results, index, pack-efficiency bench ([#2159](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2159)) ([0c81a7c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0c81a7cf818697a707b124835234724848e88a49))
* **benchmarks:** offline deterministic oneshot bench and multi-task pack bench ([#2166](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2166)) ([71b6819](https://github.com/nikolai-vysotskyi/trace-mcp/commit/71b6819e695b72c31996a8a932480988adc9b530))
* **benchmarks:** wire golden-retrieval replay gate into CI ([#2167](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2167)) ([c920812](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c92081212028d6c3ef09cf224d5f08a6cf7b82b4))
* **claude-code:** context quality and token-saving plugin hooks ([#2087](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2087)) ([24d9dab](https://github.com/nikolai-vysotskyi/trace-mcp/commit/24d9dab5b1307b5b8455a181b30a2344b4d10953))
* **clients:** add five verified MCP clients and sync client counts ([#2169](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2169)) ([ed01886](https://github.com/nikolai-vysotskyi/trace-mcp/commit/ed01886bf960b9ebba6c583e54e2444ad86fe48f))
* **clients:** broad 2026 client registry for init and desktop app ([#2163](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2163)) ([a991552](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a9915521ed30f088deea29b759892b4dab7968b0))
* **cli:** project guide for focused context and next steps ([#2092](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2092)) ([6f0c6bd](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6f0c6bda12939a2ed5463e7f3d18f59363e9d629))
* **cli:** Rust stdio serve daemon proxy session parity ([#2123](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2123)) ([b843b7a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b843b7afc2b8bd6dbb68545a7a63c414a2c42397))
* **codex:** plugin hooks and context quality guidance ([#2093](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2093)) ([c894271](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c8942718e22d3d273fcc870f30a1b9051ea06cd7))
* **context:** guarantee changed-symbol bodies in PR review context within budget ([#2024](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2024)) ([d81108f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d81108f92b715c99c0a5e6e84a23a75c19dc432a))
* **daemon:** /mcp session router parity - resolution, sessions, notifications ([#2121](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2121)) ([a66d672](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a66d67288c83bd071f92cdba3fd5fd62f3026bc4))
* **daemon:** AI REST API - ask, ask sessions, benchmark lab ([#2118](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2118)) ([4d0cdec](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4d0cdecdf06dd6422f454eb61878562f75aadbc9))
* **daemon:** auto-prune projects whose folder no longer exists ([#2181](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2181)) ([854ad31](https://github.com/nikolai-vysotskyi/trace-mcp/commit/854ad31ca8f968fdd5950446773ac97bfc825cee))
* **daemon:** CLI lifecycle parity - daemon commands, logs, supervision ([#2117](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2117)) ([3d878ea](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3d878ea3428d9d90cbde28233163865331f4c87c))
* **daemon:** core REST API - settings, stats, savings, dashboard ([#2119](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2119)) ([ba27c8e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/ba27c8e3e0ef36ea4d420a48476778e08cb136fc))
* **daemon:** memory REST API - decisions, corpora, sessions ([#2122](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2122)) ([6a46701](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6a46701ab9c71dec7475d5aeeb188364578ad24e))
* **daemon:** project analysis REST API (graph, quality, stats, smells, security, coverage, files) ([#2120](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2120)) ([5b92452](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5b9245298f089030b4f6242afd848d8171ad29e2))
* **daemon:** project runtime - watcher, eager/idle/LRU unload, memory guards ([#2113](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2113)) ([c570a16](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c570a16759039238f53f61733a7a497a3fcde199))
* **daemon:** projects extras API - journal, subprojects, services ([#2115](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2115)) ([2e13f3c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2e13f3cb51a479c6a3c71f101b9f22bd60af02bd))
* **daemon:** worktree branch index manager and worktree API ([#2116](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2116)) ([509fd4b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/509fd4be76135232283901b689a900d4972a253f))
* **engine:** make Rust the default engine with Node.js opt-in ([#2170](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2170)) ([12105c9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/12105c9f415f58683432b80e930645bd57c29015))
* **launcher:** native trace-mcp-launcher routing serve to the Rust engine ([#2112](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2112)) ([d20e9f9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d20e9f9c69fb32c010afca82cbcd8cdd45e240ae))
* **memory:** dedupe, rank and compact decisions for relevant context ([#2106](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2106)) ([b2ecd6c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b2ecd6cfa74d4b8dc34f0e470e8e46c09159508a))
* **oneshot:** accept medium effort and default high for create+HTML ([#2206](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2206)) ([7fbad6c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7fbad6c99af7ed30c8efee77451bf62652da4a24))
* **oneshot:** add greenfield quality bar and fix 300s timeout ceiling ([#2193](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2193)) ([f3dc3e3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f3dc3e38fb96b877c6d10b7bddf881783518b0cf))
* **oneshot:** headless single-call pack -&gt; verify_patch runner ([#2156](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2156)) ([9b34435](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9b34435544fd7713f9418285fb8bc5f9f55cf051))
* **oneshot:** strengthen quality verification and research-first prompt ([#2195](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2195)) ([f6e80a1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f6e80a188503e8b126b8380c1e6e66bfb0b9526e))
* **oneshot:** zero-config consent and OpenCode credential discovery ([#2158](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2158)) ([0bcbd1d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0bcbd1d089b1f5937c4f06479fc6806bfdfb7c56))
* **opencode:** cut agent+MCP token overhead on existing repos (post-pack stop, slim hints, pack budget, permissions backstop) ([#2200](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2200)) ([8d1f051](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8d1f0513654ff531af3f19af9fa26e494f0e5f82))
* **opencode:** one-shot pack -&gt; verify_patch delegated workflow ([#2149](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2149)) ([9339821](https://github.com/nikolai-vysotskyi/trace-mcp/commit/933982192007a2c49dbc6da927f0aaaa9e94b5ff))
* **opencode:** plugin, hooks and verified setup for trace-mcp ([#2090](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2090)) ([6e0989f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6e0989f7fdc9d6d6d273d7dc1be6d531799a8876))
* **orchestrator:** verified trace-mcp connector and integration ([#2088](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2088)) ([e55c88e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e55c88e7b3e305a62edb9efcbbad21b788e765c1))
* **output-format:** add auto TOON mode with 15% byte threshold ([#2164](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2164)) ([7e92e11](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7e92e11225a12e9eb92855e6c4241323704ed0c8))
* **packaging:** wire safe Rust engine selection and staging ([#2069](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2069)) ([4bde3f0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4bde3f0879ad4feec66efd31d9fa8c14e89c09d2))
* **retrieval:** improve ranking, evidence and token efficiency ([#2086](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2086)) ([843b8e1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/843b8e19997a71626f5f8c9d345fdd0a296fe8f7))
* **retrieval:** uniform retrieval verdict and reason codes across TS and Rust ([#2172](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2172)) ([979b3bc](https://github.com/nikolai-vysotskyi/trace-mcp/commit/979b3bc6cc90398f38c961388ceb1a1d03296c1d))
* **rust-ai:** add feature-gated embeddings pipeline foundation (WP-J) ([#2037](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2037)) ([54cd10c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/54cd10ccf11a47e1faa8d163bf3c0da1c71e04b9))
* **rust-analysis:** higher-signal compact findings ([#2107](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2107)) ([507afd0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/507afd0f287bd087cb2edafdec698c54d57ad9a0))
* **rust-cli:** port CLI commands, config discovery and env contract (WP-H) ([#2048](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2048)) ([263e53b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/263e53b9161e95dad3fd82262a51c58ade651e52))
* **rust-cli:** port client config writers and launcher/packaging hooks (WP-K) ([#2047](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2047)) ([4a3e68a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4a3e68a7c4d2513cfdf62efbf5907e9fef59faa2))
* **rust-core:** higher-signal compact tool content ([#2108](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2108)) ([a9a4113](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a9a4113409030d863725193119df51fda308920d))
* **rust-daemon:** add HTTP daemon and project registry (WP-I) ([#2044](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2044)) ([e8c40b4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e8c40b42b99e92a1c4fa609baa620654ac2d0f1f))
* **rust-framework:** concise evidence-rich framework output ([#2102](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2102)) ([d2a8397](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d2a8397d0f5d107e677d71058046087199784d7e))
* **rust-index:** port backend/framework integrations batch 3 (WP-E3) ([#2041](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2041)) ([d1dc931](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d1dc93195153df8344b4c125b1d941bf8ac4dd77))
* **rust-index:** port web/framework integrations batch 2 (WP-E2) ([#2045](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2045)) ([b3482fc](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b3482fc8b5afbf7d25f57e77d8ee1a36f712434c))
* **rust-mcp:** port analysis/quality/refactoring tools (WP-F3) ([#2043](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2043)) ([9af7c46](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9af7c46c3d9e12bbb35464228795a539c6b508cb))
* **rust-mcp:** port core navigation tools to Rust ([#2031](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2031)) ([f458401](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f45840106a767db4c353ae2e22451eea68fb39cf))
* **rust-mcp:** port core/projects/git tool family (WP-F1) ([#2042](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2042)) ([23a8a72](https://github.com/nikolai-vysotskyi/trace-mcp/commit/23a8a72caf30cf90b1b53a9a24f3df7d82997a17))
* **rust-mcp:** port framework/advanced tools (WP-F4) ([#2038](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2038)) ([174ea3b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/174ea3b9f469fb1085eb74f32f20cd98425b2b59))
* **rust-mcp:** port memory/knowledge/state/session tools (WP-F2) ([#2039](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2039)) ([4c73b25](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4c73b25537ceaf7238d7dbcc735f13779178dbd9))
* **rust-mcp:** port resources, presets, instructions and TOON surface (WP-G) ([#2046](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2046)) ([a90a1fc](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a90a1fc5e986085cb01ae8b2eeaafdca40099757))
* **rust-mcp:** port search/retrieval parity ([#2034](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2034)) ([654d11d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/654d11d9ac3541a15d2c883fe1f66092dc3e82ec))
* **rust-memory:** concise relevant decision context ([#2084](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2084)) ([20937d4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/20937d4148acff98b6d419439fb6bc8452a1b7d9))
* **rust-parse:** port C, C++ and Rust language plugins ([#2030](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2030)) ([e36bed5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e36bed5f8d3dd0328e7c02ddf2ad53b7e9f7df7e))
* **rust-parse:** port Java, Kotlin and C# language plugins ([#2028](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2028)) ([0074af2](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0074af26235c714b11572de467af7ffd6427167a))
* **rust-parse:** port Python, Go and Ruby language plugins ([#2029](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2029)) ([6bc70fb](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6bc70fbda14f5a4ede50612a28e433270abd09d5))
* **rust-parse:** port SQL and additional language plugins (WP-B5) ([#2040](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2040)) ([46232fc](https://github.com/nikolai-vysotskyi/trace-mcp/commit/46232fc2e0c88f1086f002a99d9c7f777f5189f6))
* **rust-store:** complete v37 repositories, heritage and bulk FTS parity ([#2035](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2035)) ([5a4c5eb](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5a4c5eb5fdb3d976c29b906d0e8135a827b4f56c))
* **rust-token:** token-aware cache-friendly context packing ([#2101](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2101)) ([c386c6d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c386c6dd695ebd69e72ad9e37d8bffb602fd6a3f))
* **rust:** add edge resolvers and first framework integrations (WP-E) ([#2036](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2036)) ([c6c845c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c6c845c1dbda6ee6ce1d0b913a735d779a9839c6))
* **rust:** add PHP extras and template language plugins ([#2033](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2033)) ([97c3eb7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/97c3eb7102ce439d059c19b29027b4784ccaa285))
* **rust:** add verify_patch tool and verify config section ([#2151](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2151)) ([2e4a895](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2e4a8955569f7fabb628f76063af982bc5bf2ee6))
* **rust:** close engine parity gaps for context tools, TOON auto, and resources ([#2175](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2175)) ([cf9db9d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cf9db9d00d59f898d73c59c1b2893f1e579acffc))
* **rust:** scaffold Rust rewrite workspace and vertical slice ([#2026](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2026)) ([eb484f3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/eb484f3fef04d6927d7ed4f7dd8123c5bff5e379))
* **task-context:** add deterministic pack mode to get_task_context ([#2152](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2152)) ([9bc266a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9bc266afc6358402c0e57e9622be58eb6dadbd65))
* **tools:** defer 8 on-demand meta-tools and default verbosity to minimal (ablation A1) ([#2205](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2205)) ([0de4e31](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0de4e31c3ad13ddf191ac39f039524d951237dec))
* **verify:** add verify_patch tool and verify config for delegated patches ([#2150](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2150)) ([760461e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/760461eab7552a182926dda395080646d35ddf74))
* **workflow:** profiles and focused context packets for token savings ([#2104](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2104)) ([6609ffc](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6609ffc9392144e4787c9ffba75b4ea9a76e32f9))


### Bug Fixes

* **app:** fall back when electron-updater config is missing ([#2178](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2178)) ([6898e1d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6898e1d410264b0b7d0a49db15ac8d2e55ad528d))
* **claude:** enforce routing from the first call and add one-shot pack flow ([#2201](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2201)) ([71e9905](https://github.com/nikolai-vysotskyi/trace-mcp/commit/71e9905ab6d19ef94cf15fa12d159da68e6f6e3b))
* **codex:** bounded post-pack recovery instead of hard-stop trap ([#2208](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2208)) ([91ca14a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/91ca14a9a5c7d511937f39ccf0ed434acd5bdd5f))
* **codex:** hard-force trace-mcp routing and fix tool-call bugs ([#2202](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2202)) ([3c5ef7e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3c5ef7e91e64b9f6cfe9f8b14adafdaf9a311174))
* **config:** accept fractional project_idle_unload_minutes in Rust settings validation ([#2130](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2130)) ([538797c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/538797cbacfe27968bc431ada72370980cd749f5))
* **daemon,proxy,config:** handle pre-init frames, surface delta_too_large, index Rust workspaces ([#2211](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2211)) ([27fe35b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/27fe35b17e9e624df19f7af39def7c2fd5da6632))
* **daemon:** isolate stdio sessions from foreign or disabled daemons ([#2155](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2155)) ([28cdaed](https://github.com/nikolai-vysotskyi/trace-mcp/commit/28cdaedbe9dd64a2302f6440e0437b4a73e2c404))
* **daemon:** quarantine unsafe and oversized project roots ([#2124](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2124)) ([83ffd80](https://github.com/nikolai-vysotskyi/trace-mcp/commit/83ffd80ec13892d796e40fa8af6c77a1cf876f9b))
* **daemon:** stop slow watcher walks from pinning a CPU core ([#2197](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2197)) ([ba91853](https://github.com/nikolai-vysotskyi/trace-mcp/commit/ba91853b6e3c41a70b563fff6d87566612036da7))
* **hooks:** give Windows hooks collision-free temp files ([#2212](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2212)) ([b236030](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b236030a6d2d65d331d551f84830fabb50a6535f))
* **index:** honor project filters in bounded preflight and indexing ([#2147](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2147)) ([b1884e5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b1884e51db0292fe66f78bdbb219c73e48f1d538))
* **launcher:** route shell shims to the Rust engine like the native launcher ([#2134](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2134)) ([d504fde](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d504fde28f669dcf64e043a48d9dc8868367a6de))
* make index limits advisory with one-click raise-limit recovery ([#2183](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2183)) ([be42cb9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/be42cb964f0b144ae0980753f49721645f2d085b))
* make Windows cross-platform tests pass across daemon, init, tooling, and docs ([#2192](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2192)) ([78fe03c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/78fe03c19f06e4a0a72552f7838483fcbeeca9b3))
* **oneshot:** send x-opencode-session and trace-mcp User-Agent for OpenCode Go ([#2157](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2157)) ([fd79af8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/fd79af831b1914d3bf09096e57dc3f481a222099))
* **opencode:** enforce one-shot routing and stop after applied verify_patch ([#2198](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2198)) ([1be7cec](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1be7cecf28afc89d53fa3b4c7f9eae4fd8bd836e))
* **pack:** keep named files and gate bodies in the pack, match CRLF edits ([#2213](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2213)) ([4a3e673](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4a3e6738120d4ab27d21847eb6b7c347ea181cff))
* **pack:** recall edit-pack routes and detect greenfield create mode ([#2209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2209)) ([b20b0f8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b20b0f83609d3027e40cffd5164219d49782146c))
* **release:** keep Rust workspace version in sync with releases ([#2191](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2191)) ([bf6b3de](https://github.com/nikolai-vysotskyi/trace-mcp/commit/bf6b3deb6281b4de94452d3242a1225955b991ea))
* **rust:** align pack_context markdown with TS file sections ([#2182](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2182)) ([a9ad0a5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a9ad0a50de0986d997d8684266486aa6eeaae59f))
* **rust:** never treat home global config as project-local ([#2185](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2185)) ([486be98](https://github.com/nikolai-vysotskyi/trace-mcp/commit/486be98ead0f04e89ac9350cd099ca3b5c4e6da0))
* **security:** harden daemon HTTP boundary and settings exposure ([#2176](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2176)) ([2e11e9c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2e11e9c1e4adac02c85216c57d4a9d9c9d27904f))
* **task-pack:** raise existing-repo budget and rank key files ([#2154](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2154)) ([e776bc0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e776bc0505be0bcdc01d2b3ec1733f60f1368db7))
* **task-pack:** resolve route handlers and keep method bodies in tight packs ([#2173](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2173)) ([538088d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/538088da8a9d7015be99c4e765ab8652b3eb9ceb))
* **verify_patch:** filter unchanged auto checks and create-mode completeness ([#2153](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2153)) ([0f3d2a3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0f3d2a39ccb9739cc06cc950a212b74bae86e684))


### Performance

* **app:** gate offscreen work and cap graph GPU buffers ([#2137](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2137)) ([9604792](https://github.com/nikolai-vysotskyi/trace-mcp/commit/960479210d6679fc2a43b760636f122fe3933d10))
* cache SQLite statement wrappers and bound serve V8 heap growth (resource profile P1+P2) ([#2203](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2203)) ([9640f2d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9640f2d749494ff26d20bd0bcacf1f15f410b0d5))
* **cli:** cut stdio proxy footprint, threads, and idle wakeups ([#2132](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2132)) ([ebe87f5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/ebe87f53b62d69dd67ed1d3551f158360d485740))
* **codex:** trim guidance to routing core and drop dead post-edit checklist (ablation A2) ([#2207](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2207)) ([51aa458](https://github.com/nikolai-vysotskyi/trace-mcp/commit/51aa458ddd307450d44b85ab5a2cdd4eec873288))
* **daemon:** back off watcher polls and reuse snapshots ([#2125](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2125)) ([88496ee](https://github.com/nikolai-vysotskyi/trace-mcp/commit/88496ee92d315907a9a59e2b4b0798f7e1c6aee3))
* **daemon:** bound REST analysis caches and read profile ([#2126](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2126)) ([7219fc0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7219fc06903d58defa5044cac93bb0dded9f7cfc))
* **daemon:** cache graph/smells responses and harden lifecycle ([#2071](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2071)) ([28d9fd5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/28d9fd50ef6effff4e53c6298480c53751acd872))
* **daemon:** cache large graph response bodies ([#2131](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2131)) ([cdb6a59](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cdb6a59cb9181c5fb2fd18ff6617a1573d106194))
* **daemon:** cut idle CPU and wakeups ([#2139](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2139)) ([acf623e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/acf623eb3c1b01872c83831e83a443187c85cb85))
* **daemon:** cut worktree-index sync allocations to changed paths ([#2133](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2133)) ([d3f11e7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d3f11e7fcf47c92d7749c203e36ea1234709ca3f))
* **daemon:** relieve allocator pressure and guard on physical footprint ([#2127](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2127)) ([1b744eb](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1b744eb4dfa44ea14495885dff16bb3657307437))
* **daemon:** shrink and speed up symbol graph responses ([#2143](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2143)) ([aaadd6e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/aaadd6e225f6f88b4e3bf5b450259ed58fe3a1dc))
* **hooks:** smarter routing and compact context injection ([#2109](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2109)) ([d489dce](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d489dcefe76b2a21c8de85b74031bff427ce3c55))
* **index:** bound edge-resolution peak memory with chunked resolve ([#2144](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2144)) ([dab5e99](https://github.com/nikolai-vysotskyi/trace-mcp/commit/dab5e9971b63b420046804d62beba64ea5f6f822))
* **index:** bound indexing memory with chunked persists and scoped queries ([#2128](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2128)) ([7c1f858](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7c1f858d056b39130df87058e07ffdb055305740))
* **index:** project full-index loads and overlap bulk extraction ([#2136](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2136)) ([cdef64b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cdef64b0556f74d382f6bc472a0ea8f562246a46))
* **index:** scope integration edge and import lookups to referenced rows ([#2138](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2138)) ([2c30514](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2c30514bde0403f1a298485ec8a7c544b4cb63dd))
* **index:** stat-gate warm reindex and fix candidate count ([#2142](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2142)) ([eeb4e39](https://github.com/nikolai-vysotskyi/trace-mcp/commit/eeb4e3901059b50421e5845e5578cd6a8441609a))
* **index:** trim walk and per-file extraction allocations ([#2135](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2135)) ([0519f20](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0519f20d26f62e256babbd5b9ebbfe5738a4b294))
* **opencode:** default v2 to Code Mode and compact routing prompt assets ([#2145](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2145)) ([fcf02dc](https://github.com/nikolai-vysotskyi/trace-mcp/commit/fcf02dc22f74fa2668bc10042af5a1bc702e360c))
* **packaging:** slim app payload with Rust engine ([#2082](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2082)) ([eac6cad](https://github.com/nikolai-vysotskyi/trace-mcp/commit/eac6cadc6828a20522f07b21488dc777eae8c2df))
* **packaging:** trim TS fallback distribution weight ([#2070](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2070)) ([880bf61](https://github.com/nikolai-vysotskyi/trace-mcp/commit/880bf615811b0ed03193aae9b01ebe3e6b2e67ae))
* **prompt:** compact host-aware instructions ([#2105](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2105)) ([c7280ca](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c7280ca36158975b35c767e0641962b19530c260))
* **proxy:** shrink startup module graph of the daemon-attached stdio proxy ([#2140](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2140)) ([61855e8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/61855e8590792688602ff862b6cc8fef33f001e1))
* **rust-context:** tighter relevant context assembly ([#2096](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2096)) ([b0055de](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b0055de5eb608f4cf833b07cd129a94cf5aebf3a))
* **rust-daemon:** reduce memory footprint and connection overhead ([#2058](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2058)) ([def714d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/def714da8ac9a3c5ca8e249b045ae9b2efb07698))
* **rust-daemon:** second pass protocol and concurrency ([#2073](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2073)) ([2e9d10d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2e9d10d9d87e2300646f1cb71578da320cf21787))
* **rust-index:** cache resolver graphs and cut per-import allocations ([#2057](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2057)) ([b79dde1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b79dde1bc4b30045f7480a7aa4611309e0dfc305))
* **rust-index:** reduce resolve cleanup and edge prep overhead ([#2067](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2067)) ([15bb6ce](https://github.com/nikolai-vysotskyi/trace-mcp/commit/15bb6cecf876ad65edd615293e9ea9e204cb924b))
* **rust-index:** resolve stage deep optimization ([#2095](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2095)) ([8a506ea](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8a506ead7979637734158a0f85c46248d9f02b71))
* **rust-index:** scope incremental web integrations and cleanup ([#2065](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2065)) ([fa1f5a6](https://github.com/nikolai-vysotskyi/trace-mcp/commit/fa1f5a63b70f61ebe69528e357e3c219a9677449))
* **rust-mcp:** budgeted task_context and cached page rank ([#2064](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2064)) ([45ccfa9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/45ccfa90b215a89612602555c7834765f83aff9d))
* **rust-mcp:** cache tool metadata and cut request allocations ([#2059](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2059)) ([fcf1ebf](https://github.com/nikolai-vysotskyi/trace-mcp/commit/fcf1ebfcec51459165facac4f6aac66106471d16))
* **rust-mcp:** second pass navigation tool queries and allocations ([#2077](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2077)) ([15e9160](https://github.com/nikolai-vysotskyi/trace-mcp/commit/15e9160b79da01b4486139ee269ee1b4ad60b349))
* **rust-mcp:** second pass protocol serialization and dispatch ([#2078](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2078)) ([cd97a59](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cd97a592db204b97799fe5d95fa9b88df68e65ac))
* **rust-parse:** cut tree-sitter traversal and allocation overhead ([#2066](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2066)) ([451e159](https://github.com/nikolai-vysotskyi/trace-mcp/commit/451e159f466b087c7435f7b1286f74204698bee3))
* **rust-parse:** second pass traversal and plugin allocations ([#2076](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2076)) ([ee28a14](https://github.com/nikolai-vysotskyi/trace-mcp/commit/ee28a1471d3bc2ccd8c1ad9263701265efd186cc))
* **rust-parse:** third pass TypeScript/JavaScript/PHP hot paths ([#2097](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2097)) ([128cc29](https://github.com/nikolai-vysotskyi/trace-mcp/commit/128cc2936790ba25e41f505ed850bae81cda2d3e))
* **rust-search:** second pass FTS/LIKE scans and fuzzy miss cost ([#2075](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2075)) ([779a445](https://github.com/nikolai-vysotskyi/trace-mcp/commit/779a4457fc6971245ee2c9294a2fac3cdd505cac))
* **rust-store:** batch writes and tune SQLite/FTS persistence ([#2063](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2063)) ([4d755fe](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4d755fe3566bddb234ef8935b1a6ffba155e1c07))
* **rust-store:** hot query plans and startup audit ([#2099](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2099)) ([d209918](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d209918b864c7c1d1d6ba8b10f1e1706f1474975))
* **rust-store:** second pass SQLite persistence and startup ([#2080](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2080)) ([7466162](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7466162afde27dab94114f10228912101f15f66a))
* **rust:** add criterion benchmarks and release perf gate ([#2053](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2053)) ([cf176f8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cf176f85d1110a585b560d3a5ac212eba4d8a311))
* **rust:** bound idle daemon memory retention ([#2184](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2184)) ([bb1412d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/bb1412d7c749a9e79ab1d36dc453939fe34ef311))
* **rust:** bound per-session MCP memory and share tool metadata ([#2100](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2100)) ([82388f1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/82388f1d9f55525e8b243a825d8f338616650980))
* **rust:** lightweight binary, startup and allocator tuning ([#2074](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2074)) ([9c420d1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9c420d114f94decccfcd1310e27ceb1574c468b0))
* **rust:** measure peak RSS and memory gate ([#2060](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2060)) ([7e7eb50](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7e7eb50baaf6b69d7d2ce44b989a674210d1be30))
* **rust:** optimize FTS/LIKE search and result allocations ([#2062](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2062)) ([efd13b5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/efd13b5a168c6f1b10941a7033ee5e214c09cd5d))
* **rust:** parallel repository indexing and incremental file index ([#2055](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2055)) ([e7d4da9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e7d4da94e754a4f5aa72bbfcbfb995e88e8d2c0a))
* **rust:** profile-guided optimization study and script ([#2085](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2085)) ([127b322](https://github.com/nikolai-vysotskyi/trace-mcp/commit/127b32280c47fae33a77a8be809cceacd047b84b))
* **rust:** release profile and parser/regex caching ([#2054](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2054)) ([883fe61](https://github.com/nikolai-vysotskyi/trace-mcp/commit/883fe6175dc1f1d115f1f4e6a494f3f3c8dc01aa))
* **store:** stop quadratic symbol scans on forced reindex ([#2141](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2141)) ([f72d88c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f72d88cae122ab50d05087cce051e429a8f49397))
* **task-pack:** port v2 structural pack to Rust ([#2171](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2171)) ([a8fd9c0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a8fd9c0ccd272b51ecaf17e53f2d6bdd8f1ee6bf))
* **task-pack:** structural truncation, better selection, lower pack token cost ([#2162](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2162)) ([1ca7e58](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1ca7e58c5632ee1e930b6ecc4d14c1112d5f482b))
* **tokens:** compact responses, budgets and accounting ([#2091](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2091)) ([5602c1d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5602c1d600fcd2b4d3569adf02a4ec6ef332d9ad))
* **tools:** cap oversized MCP results and dedupe repeat reads (A4) ([#2204](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2204)) ([38ef490](https://github.com/nikolai-vysotskyi/trace-mcp/commit/38ef4901207b83671e2b0cf925b29e238d40bbef))
* **tools:** compact navigation payloads and relax multi-term search recall ([#2146](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2146)) ([4c4537d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4c4537d7ec557df3bbc04ea29fa8aae62760f5d8))
* **tools:** trim default minimal tool surface to 19 tools ([#2148](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2148)) ([111edaf](https://github.com/nikolai-vysotskyi/trace-mcp/commit/111edafc74a963eab5ecc57eab9b2c82d768aec8))
* **ts:** lazy-load CLI and server startup imports ([#2072](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2072)) ([944b001](https://github.com/nikolai-vysotskyi/trace-mcp/commit/944b0019e70e01f8424871bfb90359169dc8ed11))


### Refactoring

* **rust:** core hygiene, error context and content regression tests ([#2103](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2103)) ([58b858d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/58b858d4b0db97328bef0b0a64140fc6ee46a7bb))


### Documentation

* **benchmarks:** add Claude and Codex with/without comparison and demos ([#2214](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2214)) ([7b4d3c3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7b4d3c3252de0550c2e93cc49cd6ba9eb38fd5cf))
* **benchmarks:** mark PR-context benchmark historical before 4.0.0 ([#2190](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2190)) ([a11c736](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a11c7364dde63c4a4ddaf8208590a0ed8a81c7c7))
* **benchmarks:** publish 4.0.0-rc.10 one-shot runner results ([#2177](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2177)) ([48ba6d8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/48ba6d8fb8bc0d69b9cdebb8617ff8f6609cb99d))
* **benchmarks:** simplify benchmark presentation and add Nokia demos ([#2188](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2188)) ([74a0aba](https://github.com/nikolai-vysotskyi/trace-mcp/commit/74a0aba50fb166137f77641ff939911b750187db))
* **clients:** sync 42-client support across README, landing and configuration ([#2168](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2168)) ([9d97f36](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9d97f361402dc01540b0cf96d9d9fb36b7e29aac))
* **demos:** add static Nokia 3310 benchmark demo pages ([#2187](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2187)) ([8aacd38](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8aacd38f55796a85eabab24f4215408179f6c5d6))
* move JSON-LD into head schema includes and make comparisons/benchmarks scannable ([#2180](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2180)) ([cab664b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cab664be399a2cef653fa9503fecf59ba84b7e56))
* **quality:** add Zodchi analysis and integration spec ([#2083](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2083)) ([d6415f8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d6415f86f33f33edd474004763b0d2379249bf0e))
* showcase one-shot runner benchmarks and client support ([#2160](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2160)) ([597892f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/597892fd157a2b0484e75dd3145e4e3ca63f8b7b))


### Tests

* **daemon:** REST parity contract, goldens and differential harness ([#2114](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2114)) ([cc13c2e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/cc13c2ecb2588a946a7899bfc67a6e3d556e01ce))
* **oneshot:** cover transient DNS failure in auto-consent ([#2165](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2165)) ([7b53027](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7b53027c24b7a4365bbf7ff31d28addc1eaa82e5))
* **quality:** context quality and token economy benchmark ([#2094](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2094)) ([8ce30e0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8ce30e029caffaad85e47ed3b2ec50570d1f0f59))
* **rust:** add conformance replay and differential harness ([#2032](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2032)) ([256cc65](https://github.com/nikolai-vysotskyi/trace-mcp/commit/256cc659d3600432a286ee60d54595fbccc2f80f))
* **store:** verify FILE temp_store at FTS rebuild points ([#2129](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2129)) ([742cd13](https://github.com/nikolai-vysotskyi/trace-mcp/commit/742cd13b61bf14d57238495a6eb7c710a9f9fe2f))
* **task-pack:** cover phase-3 full promotion and Cyrillic behavior cues ([#2174](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2174)) ([392f473](https://github.com/nikolai-vysotskyi/trace-mcp/commit/392f473c34f54fa1c6859317c7eb8b7fdf27c661))
* **tokens:** token-economy benchmark and regression harness ([#2110](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2110)) ([d33a541](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d33a541efa95f7acd5a41324c237f71ab077fa0f))


### Chores

* **experiments:** add Rust parse + SQLite FTS5 PoC spike ([#2025](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2025)) ([2c4682e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2c4682e0c900ed34ef44a244c8206c18586530d0))
* **release:** pin next release to 4.0.0 ([#2189](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2189)) ([824fbb1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/824fbb1640a12df891890e08f1dc987ba7e6de1b))


### CI/CD

* fast PR gate, merge-queue full matrix, and load-independent flake guards ([#2111](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2111)) ([179784b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/179784b6ef33d421c199239df3bd89396217dedd))
* **rust:** cache dependencies and split Rust CI jobs ([#2056](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2056)) ([a442623](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a442623d5188667e1327f47f2efecb4d5fc1950d))
* **rust:** scheduled performance regression workflow ([#2068](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2068)) ([1f4b5c4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1f4b5c4750488f111ada9d2429282768473e8773))
* **ts:** speed up test suite and Windows cross-platform job ([#2081](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2081)) ([d2b2dc5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d2b2dc5ffd314161afb8347c7ec7196bef6be15c))

## [3.48.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.48.0...v3.48.1) (2026-12-20)


### Bug Fixes

* **app:** fix clients search field height and keep no trace-mcp label intact ([#2015](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2015)) ([f679218](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f67921839612b09d353a1505b599e30c8ae90943))

## [3.48.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.47.0...v3.48.0) (2026-12-20)


### Features

* **clients:** add Orchestrator (AO) support and client search ([#2012](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2012)) ([2185909](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2185909f31a81ab78ac79c85a75b36ae5a153c6b))


### Bug Fixes

* **app:** align Benchmark Lab empty state with Dashboard nav ([#2014](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2014)) ([8c537d2](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8c537d2e02af779c2ecdadc2028779e6f3dd7e14))
* **app:** clarify Benchmark Lab labels and trim summary copy ([#2010](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2010)) ([6282c8f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6282c8f5cb590614428fce14f5d3b37333832a65))
* **app:** localize remaining hardcoded and untranslated strings ([#2011](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2011)) ([8fd262e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8fd262e2cb93d194f042bcfbb6c00f35837b96f6))

## [3.47.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.46.0...v3.47.0) (2026-12-20)


### Features

* **docs:** redesign landing page with product demo video ([599b586](https://github.com/nikolai-vysotskyi/trace-mcp/commit/599b5868eca4b8397431f4262229e66876cf94cb))


### Bug Fixes

* Opus 5.5 pricing, partial savings windows, honest Benchmark Lab ([#2009](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2009)) ([2667b43](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2667b43da591168eae0fd4f766a0e71a55deaef7))

## [3.46.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.45.4...v3.46.0) (2026-12-18)


### Features

* **app:** Usage Savings tab priced at Opus with 7/30/90-day periods ([#2007](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2007)) ([bb4bb3b](https://github.com/nikolai-vysotskyi/trace-mcp/commit/bb4bb3b6f79eae29af98c937d3202fe1e43e21ad))


### Chores

* **app-deps-dev:** bump the development-minor-patch group ([#1997](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1997)) ([1a9888c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1a9888c36547f21e72f6b2a8d244492df00dab03))
* **app-deps-dev:** require patched minimatch 11.0.10 ([#2001](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2001)) ([8667839](https://github.com/nikolai-vysotskyi/trace-mcp/commit/86678395168533e27045322b375cb2c1865439c7))
* **ci:** bump actions/setup-node ([#2002](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2002)) ([206a56d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/206a56dff113bf3892d67ebde2230f5388fa52b8))
* **ci:** bump the github-actions-minor-patch group with 4 updates ([#1995](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1995)) ([415390f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/415390f39a009585cf46e4161a73c06a23c12848))
* **deps-dev:** bump the development-minor-patch group ([#1999](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1999)) ([b1edcad](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b1edcad912396a15b6bb0978a9c70d787d0ad019))
* **deps-dev:** bump the development-minor-patch group ([#2006](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2006)) ([a5e33ae](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a5e33aec409e71b80ab5ac4affe09865d7dd923d))
* **deps-dev:** bump the development-minor-patch group with 2 updates ([#1996](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1996)) ([9fc048d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9fc048d9533c1b35c31ec25cbdabb5701876fdaa))
* **vscode-deps-dev:** bump the development-minor-patch group ([#1998](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1998)) ([af39fdb](https://github.com/nikolai-vysotskyi/trace-mcp/commit/af39fdbf1f78b4ecc34049adec9633dee3b6bbba))
* **vscode-deps-dev:** bump vite ([#2005](https://github.com/nikolai-vysotskyi/trace-mcp/issues/2005)) ([5c7ddd2](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5c7ddd2864d1b469984e6f7b04d1dd0f7defb1ae))

## [3.45.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.45.3...v3.45.4) (2026-12-05)


### Bug Fixes

* **deps:** override dev-only tar, cross-spawn, minimatch, dompurify in app ([#1993](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1993)) ([8cb1640](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8cb1640067b205fc96f46fc9c1b2630b54b2a62a))

## [3.45.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.45.2...v3.45.3) (2026-12-03)


### Bug Fixes

* **indexer:** yield during collectFiles' primary glob walk (TRA-3312) ([#1988](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1988)) ([8b3e69a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8b3e69a3e865f4ed9caa5b290f7ff1bf691b4ab1))
* resolve registered markerless project roots (TRA-3313) ([#1989](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1989)) ([0eb0eef](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0eb0eef1aeea50e7565cf052336607c05b6016be))
* **subproject:** retry auto-sync on SQLITE_BUSY (TRA-3319) ([#1991](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1991)) ([d6bd5c1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d6bd5c110778cf78b4fdab98c923abaa406e49c9))

## [3.45.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.45.1...v3.45.2) (2026-12-01)


### Performance

* profile daemon RSS across scratch project churn (TRA-3300) ([#1986](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1986)) ([7ccf8fb](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7ccf8fba776bdca181a5fd9baf729efdb2335902))

## [3.45.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.45.0...v3.45.1) (2026-12-01)


### Bug Fixes

* **daemon:** exclude confirmed macOS sleep from lag (TRA-2583) ([#1694](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1694)) ([0b117f3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/0b117f368172da349398600ec184460a35d536cd))
* **deps:** override cross-spawn to 7.1.2 (GHSA-ghv9-86vm-4v8m) ([#1985](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1985)) ([9f1f7f4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9f1f7f43928890ad93a487db17ba5a85708389f5))
* **frameworks:** honor abort signal in inertia/tailwind resolveEdges ([#1929](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1929)) ([f9c78e3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f9c78e3c0eef3822d54379f256aa43c69d226d0a))
* **indexer:** preserve framework edges when resolveEdges fails (TRA-3159) ([#1935](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1935)) ([76830cd](https://github.com/nikolai-vysotskyi/trace-mcp/commit/76830cdbd42ec8573ab5d7ac9eec0fbe2172274c))
* **indexer:** stop closed-DB race in extractAndPersist during shutdown ([#1961](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1961)) ([dc1abc3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/dc1abc3d8649af4331c9214c2981c18338d1f48a))
* prefer configured package backup during npm swap ([#1956](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1956)) ([a9301fe](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a9301feee41b8eed998b38029a7fa6fb7e46bfda))
* **updater,launcher:** repair disk downgrade, guard launcher.env (TRA-3165) ([#1934](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1934)) ([6a340f7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/6a340f70fb4aadb2faf217e91888ca4f46d008ac))


### Chores

* **app-deps-dev:** bump jsdom from 30.1.3 to 31.0.1 in /packages/app ([#1976](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1976)) ([43b9a1f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/43b9a1fab89dfbd8466a360019d5007d71d05e68))
* **app-deps-dev:** bump react-i18next in /packages/app ([#1978](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1978)) ([83ffa27](https://github.com/nikolai-vysotskyi/trace-mcp/commit/83ffa27033c4140dc7efa8629b3532d523486a7f))
* **app-deps:** bump i18next ([#1975](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1975)) ([3a8aaa0](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3a8aaa0b2295612101e8fe98f895d483da257505))
* **ci:** bump the github-actions-minor-patch group with 5 updates ([#1977](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1977)) ([72a42be](https://github.com/nikolai-vysotskyi/trace-mcp/commit/72a42be4e9bde3a268b32bc770792ce9b7ab50a3))
* **deps-dev:** bump @get-bb/plugin-sdk ([#1981](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1981)) ([b92dde7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/b92dde759533a251475313e647e1ec268fe0fa2e))
* **deps-dev:** bump jsdom from 30.1.3 to 31.0.1 in /integrations/bb ([#1982](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1982)) ([f2aaef7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f2aaef7bcf9514f2c618fdbaea1f8a794d5bbe63))
* **deps-dev:** bump the development-minor-patch group with 2 updates ([#1979](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1979)) ([f8640b4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/f8640b41a6ccda9d6f1f9d00c81e38586112226c))
* **deps:** bump cross-spawn from 7.0.6 to 7.1.2 in /integrations/bb ([#1984](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1984)) ([85e32a9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/85e32a979f857bc5ba9b156dede62506372fefb6))
* **vscode-deps-dev:** bump vitest ([#1980](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1980)) ([8800882](https://github.com/nikolai-vysotskyi/trace-mcp/commit/880088262c918a228d51c4f49190dfe492626095))

## [3.45.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.15...v3.45.0) (2026-11-29)


### Features

* **cli:** add `trace-mcp split` to register oversized container workspaces individually ([#1973](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1973)) ([eedb241](https://github.com/nikolai-vysotskyi/trace-mcp/commit/eedb2417e6a35811399244b1d5b77ccf83b9d6a9))

## [3.44.15](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.14...v3.44.15) (2026-11-28)


### Bug Fixes

* **indexer:** resolve calls through constructor parameter properties ([#1969](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1969)) ([63ade1e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/63ade1e03c1ec4403927a0135620fbd7950cf5a4))
* make unindexed topology discoveries actionable (TRA-3248) ([#1971](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1971)) ([8d1c305](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8d1c30558f50b8711ddd48f2d149e1647b3e2b74))
* **prune:** sweep legacy noise registrations in one pass ([#1970](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1970)) ([110cab9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/110cab924cd48063a38a08176cb375e391c91873))

## [3.44.14](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.13...v3.44.14) (2026-11-27)


### Bug Fixes

* **registry:** stop auto-registering agent config homes and tmp scratch dirs ([#1968](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1968)) ([903e030](https://github.com/nikolai-vysotskyi/trace-mcp/commit/903e0303aa5db2f807fea6d953fac42dba28ee9a))


### Chores

* **app-deps-dev:** bump the development-minor-patch group across 1 directory with 7 updates ([#1966](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1966)) ([76d5935](https://github.com/nikolai-vysotskyi/trace-mcp/commit/76d593538c1839786ce426a08f56cc2496b4e013))
* **deps-dev:** bump the development-minor-patch group across 1 directory with 4 updates ([#1964](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1964)) ([5cfeac1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5cfeac18f10130c83f6d8b4d66a822a1c26aa5ef))

## [3.44.13](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.12...v3.44.13) (2026-11-27)


### Bug Fixes

* **daemon:** make session_fallbacks total/byReason gap explicit on the wire ([#1960](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1960)) ([4f4e860](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4f4e860fcb382f5ec5b304121ef118965f120bc3))
* **init:** stop registering the WorktreeCreate hook ([#1930](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1930)) ([#1963](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1963)) ([5d358a5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5d358a52c8cec0525d9344266b024f5336066dae))


### Documentation

* include Loom in the code index comparison ([#1948](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1948)) ([15a0733](https://github.com/nikolai-vysotskyi/trace-mcp/commit/15a073340a9f29406464c0800a568c31887a3e02))


### Chores

* **app-deps-dev:** bump electron in /packages/app ([#1945](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1945)) ([26acb71](https://github.com/nikolai-vysotskyi/trace-mcp/commit/26acb71a92e094ae517fa84787b8f5efdb007760))
* **ci:** bump the github-actions-minor-patch group across 1 directory with 5 updates ([#1911](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1911)) ([e62982a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e62982a58b6d969a9c01268a60cf34b72e8bf0dd))
* **deps-dev:** bump the development-minor-patch group across 1 directory with 3 updates ([#1915](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1915)) ([032af3c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/032af3c4ed6417815e67ab0d38596da35ebc2ddc))
* **deps:** bump @hono/node-server in /integrations/bb ([#1904](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1904)) ([e8da6a3](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e8da6a3d7e2e2b14c93377a27926257c5d2d9453))
* **deps:** bump hono from 4.13.13 to 4.13.23 in /integrations/bb ([#1905](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1905)) ([11f5f38](https://github.com/nikolai-vysotskyi/trace-mcp/commit/11f5f387f23f5d143705addcf4b658afaf6e7052))
* **deps:** bump the production-minor-patch group across 1 directory with 2 updates ([#1952](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1952)) ([15f27c9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/15f27c98c59eac7e7cf8777d6bcfef6f5bc396ee))
* **vscode-deps-dev:** bump the development-minor-patch group across 1 directory with 3 updates ([#1914](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1914)) ([60708b8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/60708b84a41c1a92b6d96baecf292917bee6eb79))

## [3.44.12](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.11...v3.44.12) (2026-11-26)


### Bug Fixes

* **daemon:** refuse unsupervised Multica task daemons ([#1959](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1959)) ([95ea9b2](https://github.com/nikolai-vysotskyi/trace-mcp/commit/95ea9b26452aacf79faf82cd3381b36e0371690c))
* **index:** clear found/limit when index_truncated clears (TRA-3214) ([#1953](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1953)) ([85e96c5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/85e96c5800681ab9c89f4619cee4440585fd9eaf))
* **proxy:** route nested repositories to their own index (TRA-3228) ([#1957](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1957)) ([3dee9e9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3dee9e9867aa4d7de8d40c39d9ba5d2bace5d006))
* **topology:** distinguish unindexed services from missing indexes ([#1958](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1958)) ([481b61d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/481b61dd6a5bc60f10ab0bfad582dc1ac7acaf21))


### Documentation

* **perf:** classify sleep gaps and live daemon stalls (TRA-3217) ([#1954](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1954)) ([53e4a3e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/53e4a3ed7c7310da5046394e955f65f903901d82))

## [3.44.11](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.10...v3.44.11) (2026-11-25)


### Bug Fixes

* **daemon:** register project PID off the event loop ([#1946](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1946)) ([5235a83](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5235a8349c144f1efb39c350d84bda2465719356))
* Node 26 daemon runtime — release extract-worker memory, dependency patches, CI leg ([#1951](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1951)) ([1edec86](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1edec864fbb4dfbf8d4975ebdd8619292e938ad2))
* **router:** let a session pinned local go back to the daemon ([#1950](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1950)) ([482c919](https://github.com/nikolai-vysotskyi/trace-mcp/commit/482c919c5b2a773045bc5c0f2bf805c0763ba38e))


### Performance

* **index:** stop umbrella-root index bloat and no-op reconcile spikes ([#1949](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1949)) ([7be2199](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7be21996f66db619e29cf8c1a3803c62212c13e4))

## [3.44.10](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.9...v3.44.10) (2026-11-22)


### Bug Fixes

* **memory:** catch truncated-contraction tails in endsMidClause ([#1936](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1936)) ([4a7ac57](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4a7ac57182c5be34944ea82a67d53aaf1f8a5cc2))


### Documentation

* distinguish daemon RSS from physical footprint ([#1933](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1933)) ([a0b7173](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a0b7173871881e60e84136a56a63e4713ae1da60))

## [3.44.9](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.8...v3.44.9) (2026-11-22)


### Bug Fixes

* **memory:** bound mined context at word boundaries ([#1937](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1937)) ([9464e0d](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9464e0d1f219c474343a54a258c6b2df746e9e1c))

## [3.44.8](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.7...v3.44.8) (2026-11-22)


### Bug Fixes

* prevent watchdog kill after macOS wake (TRA-2622) ([#1709](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1709)) ([dc0b232](https://github.com/nikolai-vysotskyi/trace-mcp/commit/dc0b232a4b5825ae3ab853048c050c97a4943f6c))

## [3.44.7](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.6...v3.44.7) (2026-11-21)


### Bug Fixes

* bound daemon indexing log payloads ([#1932](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1932)) ([7f1b79f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/7f1b79f8c060c87d290bc6aa11666a6c5200c496))
* **registry:** exclude git worktrees from unregistered-nested-repo scan ([#1928](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1928)) ([e2f37d1](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e2f37d196b88d27dfb581e6d02cfe10570b48177))
* **security-scan:** downgrade self-PID /proc reads off CWE-22 high (TRA-3077) ([#1907](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1907)) ([be9d361](https://github.com/nikolai-vysotskyi/trace-mcp/commit/be9d3617b735bfcbbbbb5c96622d9e12fb6b62f2))

## [3.44.6](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.5...v3.44.6) (2026-11-19)


### Bug Fixes

* **release:** run npm publish after verified dispatch ([#1927](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1927)) ([47cf177](https://github.com/nikolai-vysotskyi/trace-mcp/commit/47cf1776a94943cbb428442b358533e320037502))
* **release:** verify draft manifests through authenticated asset API ([#1925](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1925)) ([e5492a7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/e5492a7df0c3c98a2267c92121e44901cb71c627))

## [3.44.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.4...v3.44.5) (2026-11-19)


### Bug Fixes

* **release:** hide incomplete releases until assets verify ([#1923](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1923)) ([293c30a](https://github.com/nikolai-vysotskyi/trace-mcp/commit/293c30a0a8f353b9333b74e96205fd2df5033a58))

## [3.44.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.3...v3.44.4) (2026-11-19)


### Bug Fixes

* **ai:** retry the embedding backlog on a timer, not just on file edits (TRA-3099) ([#1918](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1918)) ([8fc1653](https://github.com/nikolai-vysotskyi/trace-mcp/commit/8fc165373bfa8d4f7c5ce7a02befa4d14c41b2f2))
* **doctor:** report truncated registered indexes ([#1920](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1920)) ([55cba92](https://github.com/nikolai-vysotskyi/trace-mcp/commit/55cba926cd17f0fa5a1fc47ec9045d09468d6a3d))
* **indexer:** drop Codex shell snapshot churn before read (TRA-3119) ([#1919](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1919)) ([d2d49ab](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d2d49ab3ef1d0081daff6ed1f341930ad89105ab))
* **navigation:** accept absolute worktree paths in get_outline ([#1922](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1922)) ([4c8c21e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/4c8c21e0af30f137a74eaf5b86c32ebca5b2cc51))

## [3.44.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.2...v3.44.3) (2026-11-16)


### Tests

* **daemon:** tolerate macOS runner jitter in proxy handshake ([#1916](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1916)) ([3901cfd](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3901cfdb8dc5f0e97aad06a393a82a7ee91327e2))

## [3.44.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.1...v3.44.2) (2026-11-16)


### Bug Fixes

* **indexer:** bound env-file indexing to the pipeline's abort signal (TRA-3061) ([#1908](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1908)) ([11ade33](https://github.com/nikolai-vysotskyi/trace-mcp/commit/11ade3342e6fd60717938f061cbaf16bf6f648bd))


### Documentation

* record v3.44.1 daemon pressure recovery sample ([#1909](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1909)) ([5d50afb](https://github.com/nikolai-vysotskyi/trace-mcp/commit/5d50afb586a6d7908c54f0eb6d8e4efdb42b8c66))

## [3.44.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.44.0...v3.44.1) (2026-11-14)


### Bug Fixes

* **app:** time out stuck daemon CLI commands (TRA-3042) ([#1902](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1902)) ([a7837e5](https://github.com/nikolai-vysotskyi/trace-mcp/commit/a7837e5e2aecbf211c5f65b3b5a6ec577df9f467))
* **launcher:** heal stale version metadata after package update ([#1906](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1906)) ([c2e801f](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c2e801fd43a4ff16b01d3cb40b561f75d99426cb))

## [3.44.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.43.1...v3.44.0) (2026-11-10)


### Features

* **project:** surface truncation state and diagnostics in orientation tools (TRA-3000) ([#1896](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1896)) ([d39aac8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/d39aac8835505fa826023aae7c5af72121952c2c))


### Bug Fixes

* preserve logger receiver in watcher telemetry ([#1897](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1897)) ([1dbcafe](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1dbcafe98d0bab1b54523ebff534bc72c120bd77))
* replace raw NUL bytes in TypeScript sources ([#1900](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1900)) ([2a5bad7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2a5bad79590eed905b1bdcb12fa128188f9386dd))
* **watcher:** include safe project and file context on change handler failure (TRA-3008) ([#1899](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1899)) ([2deab02](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2deab02846c93bb65af8599dcc2b5a7b276962b9))

## [3.43.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.43.0...v3.43.1) (2026-11-09)


### Bug Fixes

* **bb:** stabilize Dependabot dependency updates ([#1885](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1885)) ([2981ee7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/2981ee7bab48a241b759b56ce011c8ac6d4e60ec))
* **daemon:** safely sweep orphaned session DBs and handle rollback recovery (TRA-2993) ([#1892](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1892)) ([dd4bdd7](https://github.com/nikolai-vysotskyi/trace-mcp/commit/dd4bdd7da585705729767f5364f9ee8b3d5c2c18))
* **doctor:** ignore declared multi-root children in nested repo scan ([#1895](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1895)) ([3f48cfa](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3f48cfa61823ee3cb6f5997f8b97fb332a519a90))
* **launcher:** migrate disposable cache configs (TRA-2991) ([#1891](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1891)) ([93068f4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/93068f47ddccf17c72cdb65795be71d6e699b8f3))
* **watcher:** drop out-of-include events before reindex telemetry (TRA-2984) ([#1883](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1883)) ([9241ee4](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9241ee463c2d9368163f92e4d811bd1207bf0d81))


### Documentation

* refresh sitemap.xml and lastmod after docs commits on master ([#1881](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1881)) ([c6691a9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c6691a9199cac3b6c74177db228aa356d9854e7b))

## [3.43.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.11...v3.43.0) (2026-11-08)


### Features

* **activity:** classify tool errors in journal params_summary (TRA-2981) ([#1882](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1882)) ([fb3decc](https://github.com/nikolai-vysotskyi/trace-mcp/commit/fb3decc3ddba0bca03458072fb25a4bcd5bfbff0))


### Bug Fixes

* prevent init from pinning ephemeral CLI caches ([#1874](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1874)) ([3d963d8](https://github.com/nikolai-vysotskyi/trace-mcp/commit/3d963d8ff503b99f1752f565e868ee4831c0e55a))
* restore public filename references after history rewrite ([#1879](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1879)) ([c734d02](https://github.com/nikolai-vysotskyi/trace-mcp/commit/c734d023e0bb65f85b15590b893d89606e0c3a07))


### Documentation

* add Supported by section with AssetFeed to README and homepage ([#1878](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1878)) ([dd2d64e](https://github.com/nikolai-vysotskyi/trace-mcp/commit/dd2d64e81a014e3bb9eeafef466b0f25cb9d41a7))
* point Supported by links to AssetFeed search ([#1880](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1880)) ([1a03055](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1a03055c1ab21c832372b4c2c871ec6444e83c97))
* restore sanitized public instructions and changelog ([341f9c6](https://github.com/nikolai-vysotskyi/trace-mcp/commit/341f9c675e9cf4840e1bce2d219a69a766f071cd))


### Tests

* **session:** isolate Codex home in provider tests (TRA-2965) ([#1873](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1873)) ([1fd364c](https://github.com/nikolai-vysotskyi/trace-mcp/commit/1fd364c0eefb5e094b5e34fffdacdbb52177261b))


### CI/CD

* remove GEO workflow after private migration ([9054bd9](https://github.com/nikolai-vysotskyi/trace-mcp/commit/9054bd98d47e4eaf200d686722bbd123113f5c2f))

## [3.42.11](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.10...v3.42.11) (2026-11-07)


### Bug Fixes

* **api:** bound and cache coverage route, optimize child project discovery (TRA-2928) ([#1863](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1863))
* **session:** avoid false stall warning on first entry after idle (TRA-2618) ([#1862](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1862))


### Documentation

* record daemon recovery after FSEvents storm ([#1861](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1861))
* record v3.42.10 daemon memory field sample ([#1853](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1853))


### Tests

* **daemon:** isolate test daemon and add live daemon PID guard (TRA-2946) ([#1865](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1865))
* **indexer:** add limit boundary and reconcile regression tests (TRA-2941) ([#1864](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1864))
* **proxy:** retain stdio session across package directory swap (TRA-2951) ([#1866](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1866))


### Chores

* **deps-dev:** bump @biomejs/biome from 2.5.15 to 2.6.3 in the development-minor-patch group ([#1829](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1829))

## [3.42.10](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.9...v3.42.10) (2026-11-05)


### Documentation



### Chores

* **app-deps-dev:** bump the development-minor-patch group across 1 directory with 3 updates ([#1849](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1849))
* **app-deps:** bump i18next ([#1827](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1827))
* **ci:** bump the github-actions-minor-patch group with 3 updates ([#1830](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1830))
* **vscode-deps-dev:** bump the development-minor-patch group ([#1831](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1831))

## [3.42.9](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.8...v3.42.9) (2026-11-05)


### Bug Fixes

* **daemon:** answer pre-initialize discovery probes locally (TRA-2904) ([#1846](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1846))
* **security:** improve precision for PHP escaped commands, Python constants/qualified tables, and apiBase SSRF (TRA-2900) ([#1843](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1843))
* **updater:** prevent auto-update downgrade and daemon staleness restart loops (TRA-2903) ([#1847](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1847))


### Documentation


## [3.42.8](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.7...v3.42.8) (2026-11-04)


### Bug Fixes

* **ai:** classify reranker empty response and add safe diagnostics (TRA-2803) ([#1824](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1824))
* **config:** exclude Nuxt production .output build artifacts from indexing and watcher (TRA-2896) ([#1840](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1840))
* **daemon:** align Windows daemon shim resolution and spawn js entrypoints safely (TRA-2892) ([#1838](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1838))
* **daemon:** route unpersisted project DBs to ephemeral index dir (TRA-2898) ([#1841](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1841))
* **navigation:** fall back to regex outline for existing unindexed files (TRA-2897) ([#1842](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1842))
* **smells:** do not flag CSS custom property names as credentials (TRA-2787) ([#1821](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1821))


### Performance

* **db:** index routes(controller_symbol_id) to eliminate table scan on symbol deletion ([#1822](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1822))


### Documentation


## [3.42.7](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.6...v3.42.7) (2026-10-31)


### Documentation


## [3.42.6](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.5...v3.42.6) (2026-10-30)


### Bug Fixes

* **daemon:** validate priority_threshold in /api/projects/smells (TRA-2788) ([#1815](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1815))


### Documentation

* record two-project daemon RSS plateau ([#1812](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1812))

## [3.42.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.4...v3.42.5) (2026-10-30)


### Documentation


## [3.42.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.3...v3.42.4) (2026-10-30)


### Documentation


## [3.42.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.2...v3.42.3) (2026-10-29)


### Bug Fixes

* **daemon:** resolve TopologyStore statically in project-artifacts (TRA-2778) ([#1800](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1800))
* **daemon:** tolerate symlink aliases in topology and project removal (TRA-2782) ([#1805](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1805))
* **registry:** tolerate symlink aliases in unregisterProject (TRA-2778) ([#1802](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1802))


### Documentation



### Tests

* **daemon:** restore project removal CI coverage (TRA-2781) ([#1803](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1803))

## [3.42.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.1...v3.42.2) (2026-10-29)


### Bug Fixes

* correct Unicode symbol source offsets ([#1791](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1791))
* **daemon:** bound HTTP connection drain on shutdown ([#1789](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1789))
* **daemon:** bound project teardown and memory scheduler drain on shutdown (TRA-1761) ([#1796](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1796))
* **daemon:** bound ProjectRelay cache and align session idle reap (TRA-1719) ([#1797](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1797))
* support umbrella projects with nested git repos in risk hotspots (TRA-1690) ([#1794](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1794))


### Documentation

* record daemon shutdown socket overrun ([#1787](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1787))


### Chores

* **app-deps-dev:** bump the development-minor-patch group across 1 directory with 7 updates ([#1786](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1786))
* **app-deps:** bump the production-minor-patch group ([#1775](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1775))

## [3.42.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.42.0...v3.42.1) (2026-10-28)


### Bug Fixes

* **bb:** generate complete jsdom 30 lockfile (TRA-2739) ([#1778](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1778))
* **bb:** generate complete Vitest 5 lockfile (TRA-2739) ([#1777](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1777))
* **bb:** keep testing-library peer in Dependabot updates (TRA-2739) ([#1773](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1773))
* **indexer:** skip ts-heritage edges with nodes deleted mid-pass (TRA-2756) ([#1785](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1785))
* reject pnpm dlx cache as live launcher source ([#1779](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1779))


### Documentation

* **perf:** separate sleep gaps from post-wake stalls (TRA-2737) ([#1771](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1771))


### Chores

* **ci:** bump the github-actions-minor-patch group across 1 directory with 3 updates ([#1747](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1747))
* **deps-dev:** bump gpt-tokenizer ([#1746](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1746))
* **deps-dev:** bump the development-minor-patch group ([#1774](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1774))
* **deps:** bump the production-minor-patch group across 1 directory with 2 updates ([#1745](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1745))

## [3.42.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.41.0...v3.42.0) (2026-10-27)


### Features

* **cli:** add CLI/daemon version drift diagnostics and document entrypoints (TRA-2721) ([#1765](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1765))


### Bug Fixes

* **indexer:** deterministic truncation, loop prevention and partial index signals (TRA-2639) ([#1760](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1760))
* **indexer:** drop codex ephemeral churn and handle post-discovery enoent races (TRA-2640) ([#1763](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1763))
* **indexer:** preserve legitimate sources under app/ and matching codex churn dirs (TRA-2718) ([#1764](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1764))
* **plugin:** make boto3 AWS calls navigable (TRA-2715) ([#1759](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1759))
* **topology:** report missing service index databases ([#1757](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1757))


### Documentation

* record v3.41.0 daemon RSS field sample ([#1761](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1761))

## [3.41.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.40.0...v3.41.0) (2026-10-26)


### Features

* **plugin:** pymongo collection read/write edges (TRA-2706) ([#1754](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1754))
* **plugins:** add Polars plugin for DataFrame, column, join and UDF edges (TRA-2704) ([#1753](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1753))
* **plugins:** direct AWS service and resource edges for boto3 (GH [#1471](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1471)/[#1473](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1473)) ([#1752](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1752))


### Bug Fixes

* **app:** align MCP client status with disconnect action ([#1750](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1750))
* **daemon,launcher:** make package updates atomic and prevent rollback to app bundle (TRA-2687) ([#1738](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1738))
* **daemon:** GC relief before restart threshold and storage churn exclusion (TRA-2682) ([#1734](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1734))
* **deps:** patch security alerts and add bb Dependabot coverage (TRA-2689) ([#1739](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1739))


### Documentation

* record dropped FSEvents recovery during workspace checkouts ([#1735](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1735))

## [3.40.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.39.0...v3.40.0) (2026-10-25)


### Features

* **analytics:** track prompt-cache hit rate per model and provider (TRA-1681) ([#1676](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1676))


### Bug Fixes

* **cli:** use registered project for search and ask ([#1733](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1733))
* **daemon:** reject failed proxy session recovery (TRA-2665) ([#1726](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1726))
* **daemon:** throttle rapid restarts and protect live daemon from auto-spawn kill (TRA-1954) ([#1677](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1677))
* **docs:** align sitemap lastmod and mark benchmark_lab historical for 3.40.0 (TRA-2673) ([#1729](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1729))
* **proxy:** exit early on --help/--version without session bootstrap (TRA-1739) ([#1680](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1680))


### Documentation


## [3.39.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.38.0...v3.39.0) (2026-10-24)


### Features

* **analytics:** add identical-error-retry rule for failed command loops (TRA-1809) ([#1672](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1672))
* **docs:** add framework landing pages for Laravel, Vue, Nuxt, Django, Spring (TRA-1949) ([#1682](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1682))
* **memory:** deduplicate active decisions during prune ([#1671](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1671))


### Bug Fixes

* **ai:** preserve generic tags in summaries and recover cached failures ([#1718](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1718))
* **daemon:** clean ancestor subtree on nested project add and reconcile on remove (TRA-2558) ([#1687](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1687))
* **deps:** patch Zod audit and record daemon memory (TRA-2643) ([#1715](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1715))
* **indexer:** bidirectional coverage reconcile on deletions and missing_on_disk verify check (TRA-2557) ([#1686](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1686))
* **indexer:** guard against stale file and parent references on symbol insert (TRA-2551) ([#1678](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1678))
* **indexer:** honor include globs for event-driven indexing ([#1717](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1717))
* **indexer:** record and replay pending deletes on closed database (TRA-1998) ([#1679](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1679))
* **indexer:** resolve database lock in resolvePhpImportEdges via immediate transaction and bounded retry (TRA-2552) ([#1674](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1674))
* **indexer:** skip member_of edges with nodes deleted mid-pass (TRA-2649) ([#1720](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1720))
* **init:** refresh version stamp on upgrade and post-update migrations (TRA-1740) ([#1675](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1675))
* **launcher:** pair app runtime with bundled cli after node recovery (TRA-2606) ([#1702](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1702))
* **quality:** distinguish MySQL backtick identifier quotes from PHP execution operator (TRA-1667) ([#1673](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1673))
* resolve production audit advisories ([#1719](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1719))


### Documentation

* **perf:** record session-pinned daemon memory field sample (TRA-2560) ([#1684](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1684))
* **perf:** record sleep-triggered daemon watchdog kill (TRA-2621) ([#1707](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1707))
* **perf:** record v3.38.0 watcher recovery and heap sample ([#1701](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1701))
* **site:** articles catalogue hub with categories (TRA-1952) ([#1683](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1683))

## [3.38.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.10...v3.38.0) (2026-10-19)


### Features

* **sql:** PostgreSQL CTE indexing and SQL graph edges (TRA-2253) ([#1482](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1482))


### Bug Fixes

* **daemon:** immediate port bind and restart timeout under indexing load (TRA-2531) ([#1654](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1654))
* **guard:** mark empty-index outline fallback as consulted (TRA-2495) ([#1664](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1664))
* **indexer:** optimize laravel and vue resolveEdges and handle timeout cancellation (TRA-2530) ([#1653](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1653))
* **indexer:** prevent event-loop stalls during bulk indexing and concurrent reindexing (TRA-2524) ([#1648](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1648))
* **indexer:** prevent sqlite closure during in-flight edge tasks (TRA-2439) ([#1627](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1627))
* **navigation:** guard project-basename stripping and forward relocated fqn in get_symbol relay (TRA-2535) ([#1669](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1669))
* **navigation:** resolve cross-project relay, dotted symbols, and auto-indexing for get_symbol (TRA-2535) ([#1655](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1655))


### Documentation

* **perf:** mark response_tokens as historical for 3.38.0 (TRA-2550) ([#1668](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1668))
* **perf:** record v3.37.10 daemon RSS after idle project unload (TRA-2526) ([#1650](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1650))
* **site:** refresh sitemap lastmod and index updated date (TRA-2546) ([#1666](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1666))
* **site:** use concrete category hero copy (TRA-2265) ([#1506](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1506))


### Chores

* **app-deps-dev:** bump the development-minor-patch group ([#1658](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1658))
* **app-deps:** bump i18next ([#1657](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1657))
* **app-deps:** bump source-map-js to patched version (TRA-2527) ([#1652](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1652))
* **ci:** bump the github-actions-minor-patch group with 7 updates ([#1662](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1662))
* **deps-dev:** update development dependencies (TRA-2544) ([#1665](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1665))
* **deps:** bump the production-minor-patch group with 5 updates ([#1659](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1659))
* **deps:** bump tree-sitter-wasm from 2.0.2 to 2.0.4 ([#1661](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1661))

## [3.37.10](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.9...v3.37.10) (2026-10-18)


### Bug Fixes

* **memory:** prune expired decisions and deduplicate mined entries (TRA-2521) ([#1647](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1647))
* **registry:** describe excluded descendant roots accurately (TRA-2522) ([#1646](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1646))


### Documentation


## [3.37.9](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.8...v3.37.9) (2026-10-18)


### Bug Fixes

* **indexer:** prevent event-loop stalls during incremental postprocessing (TRA-2505) ([#1640](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1640))


### Documentation

* record v3.37.8 daemon idle memory observation ([#1637](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1637))

## [3.37.8](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.7...v3.37.8) (2026-10-17)


### Bug Fixes

* **daemon:** aggregate aborted watcher reindex batches on shutdown (TRA-2438) ([#1631](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1631))
* **daemon:** correlate unclean stop diagnosis with PID and time to prevent false OOM attribution (TRA-2443) ([#1630](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1630))
* **daemon:** prevent startup hang and /health starvation after restart (TRA-2442) ([#1629](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1629))
* **indexer:** exclude browser runtime caches from walk and watcher (TRA-2500) ([#1635](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1635))
* **indexer:** prevent event-loop stalls on single-file incremental reindex (TRA-2456) ([#1626](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1626))


### Documentation

* **perf:** record repeated no-change daemon stalls on 3.37.7 ([#1622](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1622))


### Tests

* **app:** deflake Clients Escape sheet dismissal test (TRA-2460) ([#1625](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1625))

## [3.37.7](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.6...v3.37.7) (2026-10-16)


### Bug Fixes

* **indexer:** ignore ML checkpoint weights and atomic swaps ([#1621](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1621))
* **indexer:** prune missing files after truncated walks ([#1620](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1620))


### Documentation


## [3.37.6](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.5...v3.37.6) (2026-10-16)


### Documentation

* **perf:** record field idle RSS ceiling breach (TRA-2459) ([#1612](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1612))

## [3.37.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.4...v3.37.5) (2026-10-15)


### Documentation


## [3.37.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.3...v3.37.4) (2026-10-14)


### Bug Fixes

* **frameworks:** make resolveEdges scope-aware to prevent timeouts (TRA-2434) ([#1603](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1603))
* **indexer:** resolve SQLite slow queries and event loop stalls (TRA-2433) ([#1602](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1602))


### Documentation

* **perf:** record v3.37.3 daemon stall baseline (TRA-2437) ([#1606](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1606))

## [3.37.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.2...v3.37.3) (2026-10-14)


### Bug Fixes

* **ci:** stabilize Windows full-suite timeouts and contention (TRA-2427) ([#1599](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1599))


### Documentation


## [3.37.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.1...v3.37.2) (2026-10-14)


### Bug Fixes

* **guard:** allow bare-origin worktree fallback (TRA-2415) ([#1595](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1595))
* **guard:** propagate consultation markers to target and intermediate project roots (TRA-2426) ([#1598](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1598))

## [3.37.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.37.0...v3.37.1) (2026-10-14)


### Bug Fixes

* **framework:** pre-filter files before event-loop yields in resolveEdges (TRA-2394) ([#1584](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1584))
* **guard:** mark batch sub-call consultations ([#1588](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1588))
* **indexer:** eliminate event loop stalls in rename detection and deep globbing (TRA-2380) ([#1586](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1586))
* **indexer:** skip Claude Code atomic-write siblings ([#1589](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1589))
* keep proxy session alive during package swap ([#1590](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1590))


### Documentation



### Chores

* **app-deps-dev:** bump the development-minor-patch group ([#1568](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1568))
* **deps-dev:** bump vite ([#1569](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1569))
* **deps:** bump pino ([#1567](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1567))
* **vscode-deps-dev:** bump the development-minor-patch group ([#1570](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1570))

## [3.37.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.7...v3.37.0) (2026-10-13)


### Features

* **worktree:** serve a linked worktree from its own branch index ([#1490](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1490))


### Bug Fixes

* exclude macOS suspend time from diagnostics and plugin timeout ([#1575](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1575))
* **indexer:** evict deleted directory contents (TRA-2371) ([#1572](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1572))


### Documentation

* distinguish macOS sleep from daemon SQLite stalls ([#1573](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1573))
* **sitemap:** refresh lastmod for configuration and config-index (TRA-2383) ([#1577](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1577))

## [3.36.7](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.6...v3.36.7) (2026-10-12)


### Bug Fixes

* **db:** skip FTS integrity write probe on read-only database connections ([#1571](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1571))
* **indexer:** resolve event loop stalls during Laravel & Blade edge resolution (TRA-2351) ([#1561](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1561))


### Documentation


## [3.36.6](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.5...v3.36.6) (2026-10-11)


### Bug Fixes

* **indexer:** time-slice Vue framework resolution (TRA-2352) ([#1559](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1559))

## [3.36.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.4...v3.36.5) (2026-10-11)


### Bug Fixes

* **gc:** report freed bytes for orphan index sweep (TRA-1650) ([#1556](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1556))

## [3.36.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.3...v3.36.4) (2026-10-11)


### Bug Fixes

* **app:** retry transient update checks and add background safety net (TRA-2104) ([#1550](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1550))
* **indexer:** time-slice framework edge insertion in storeRawEdges (TRA-2334) ([#1555](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1555))

## [3.36.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.2...v3.36.3) (2026-10-10)


### Bug Fixes

* **daemon:** heap-pressure guard and V8 OOM attribution (TRA-2056) ([#1546](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1546))
* **indexer:** downgrade IndexAbortedError in watcher change handler to warn (TRA-1903) ([#1547](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1547))
* **indexer:** drop ML checkpoint tmp siblings and rate-limit ENOENT warnings (TRA-2326) ([#1542](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1542))
* **tools:** resolve get_outline relative paths to multi-root containers (TRA-2327) ([#1544](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1544))


### Documentation

* **perf:** record live proxy session footprint (TRA-2330) ([#1548](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1548))

## [3.36.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.1...v3.36.2) (2026-10-10)


### Documentation

* record bb marketplace admission ([#1541](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1541))

## [3.36.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.36.0...v3.36.1) (2026-10-10)


### Bug Fixes

* **daemon:** evict deleted projects and clean orphan DBs in sweep (TRA-2313) ([#1535](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1535))
* **security:** triage three utility script findings and harden scanner precision (TRA-2258) ([#1509](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1509))


### Documentation


## [3.36.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.35.0...v3.36.0) (2026-10-10)


### Features

* **integrations:** deepen bb context and memory workflow ([#1531](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1531))


### Bug Fixes

* **benchmark-lab:** ship pinned fixtures in distribution package (TRA-2298) ([#1523](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1523))
* **cli:** route index-file to registered container (TRA-2299) ([#1522](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1522))
* **indexer:** ignore cancelled dropped-event reconcile ([#1529](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1529))
* **indexer:** keep daemon responsive during bulk discovery (TRA-2305) ([#1532](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1532))
* **indexer:** recover from SQLITE_BUSY on initial rebuild and use immediate transactions (TRA-2257) ([#1528](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1528))
* **indexer:** skip php-calls edges with nodes deleted mid-pass (TRA-2249) ([#1526](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1526))
* **test:** isolate plugin integration test runner and exclude from root vitest (TRA-2307) ([#1534](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1534))


### Documentation



### CI/CD

* run Semgrep via pipx to avoid Docker Hub rate limit (TRA-2301) ([#1525](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1525))

## [3.35.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.8...v3.35.0) (2026-10-09)


### Features

* **integrations:** add bb plugin integration ([#1520](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1520))
* **worktree:** flag results for files a linked worktree changed ([#1483](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1483))


### Bug Fixes

* **daemon:** retry dropped-event FK rescan and report failure (TRA-2276) ([#1513](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1513))
* **deps:** override vulnerable tinypool (TRA-2279) ([#1514](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1514))
* **indexer:** resolve reindexing event-loop stalls and slow SQLite joins (TRA-2282) ([#1515](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1515))
* **indexer:** suppress expected skip warns and aggregate skip counters (TRA-2273) ([#1510](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1510))


### Documentation



### Chores

* **app-deps-dev:** bump the development-minor-patch group across 1 directory with 3 updates ([#1500](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1500))
* **ci:** bump the github-actions-minor-patch group with 3 updates ([#1488](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1488))
* **deps-dev:** bump the development-minor-patch group across 1 directory with 4 updates ([#1501](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1501))
* **vscode-deps-dev:** bump vitest ([#1489](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1489))

## [3.34.8](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.7...v3.34.8) (2026-10-08)


### Bug Fixes

* **ai:** skip stale vectors when symbols change during embedding ([#1491](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1491))
* **daemon:** answer reindex-file once queued, stop hook and CLI double-indexing ([#1484](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1484))
* **daemon:** deduplicate project setup and confirm health loss (TRA-2248) ([#1497](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1497))
* **daemon:** exclude watcher aborts from reindex errors ([#1496](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1496))
* **security:** resolve production audit vulnerabilities and document braces exception (TRA-2247) ([#1498](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1498))
* **tools:** resolve get_outline from root sessions (TRA-2243) ([#1495](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1495))


### Documentation

* **distribution:** record 2026-10-08 sweep, classify 8 repos and harden mention-sweep (TRA-2264) ([#1502](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1502))
* **perf:** omit local hardware details from embedding eval (TRA-2239) ([#1492](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1492))
* **site:** restore compact homepage hero (TRA-2265) ([#1503](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1503))
* **site:** show concise claim and product view in hero (TRA-2265) ([#1505](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1505))

## [3.34.7](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.6...v3.34.7) (2026-09-30)


### Bug Fixes

* **daemon:** collapse aborted watcher batch to one warn, drop per-file error lines (TRA-2095) ([#1468](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1468))


### Documentation


## [3.34.6](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.5...v3.34.6) (2026-09-30)


### Bug Fixes

* **daemon:** reindex-file lock contention returns 503 + warn with holder attribution (TRA-2091) ([#1462](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1462))


### Documentation



### Chores

* **app-deps-dev:** bump the development-minor-patch group across 1 directory with 6 updates ([#1466](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1466))
* **ci:** bump the github-actions-minor-patch group across 1 directory with 3 updates ([#1436](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1436))
* **deps-dev:** bump the development-minor-patch group across 1 directory with 8 updates ([#1435](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1435))
* **deps:** bump the production-minor-patch group across 1 directory with 4 updates ([#1433](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1433))
* **vscode-deps-dev:** bump the development-minor-patch group across 1 directory with 3 updates ([#1437](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1437))


### CI/CD

* **dependabot:** drop include scope so titles parse as conventional commits (TRA-2097) ([#1464](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1464))

## [3.34.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.4...v3.34.5) (2026-09-29)


### Bug Fixes

* **daemon:** per-session/project breakdown in GET /debug/memory (TRA-2061) ([#1451](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1451))
* **db:** stop unlinking live 0-byte WAL on open (TRA-2068) ([#1456](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1456))
* **embeddings:** clean vec0 orphans on symbol delete + two-way sync (TRA-2070) ([#1454](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1454))
* **indexer:** drop cache/.reasoning_caps_*.tmp hot-churn siblings (TRA-2057) ([#1446](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1446))
* **indexer:** drop ignored/deleted .env rows on reindex (TRA-2067) ([#1455](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1455))
* **indexer:** per-project framework cache + migration closure return types (TRA-2069) ([#1458](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1458))
* **prune:** canonical-only registry matching + orphan holders sweep (TRA-2055) ([#1443](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1443))
* **reranker,proxy:** numbered scores + scaled budget + busy-stall extension (TRA-2071) ([#1457](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1457))
* **status:** clean heartbeat files of removed projects (TRA-2062) ([#1452](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1452))


### Documentation


## [3.34.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.3...v3.34.4) (2026-09-28)


### Bug Fixes

* **daemon:** last-will diagnosis on unclean start (TRA-2037) ([#1432](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1432))


### Documentation


## [3.34.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.2...v3.34.3) (2026-09-28)


### Bug Fixes

* **ai:** stop summarization re-billing the same batch forever (GH[#1423](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1423)) ([#1428](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1428))
* **daemon:** byte-cap session journal snapshots, prune pool/bookkeeping residue (TRA-2017) ([#1424](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1424))
* **daemon:** tolerate symlink-alias project roots in reindex-file path (TRA-2032) ([#1431](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1431))
* **indexer:** drop hot-churn atomic tmp siblings before any lock work (TRA-2031) ([#1430](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1430))
* **indexer:** drop hot-churn runtime state before any lock work (TRA-2021) ([#1425](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1425))


### Documentation



### Tests

* **daemon:** harden stall-watchdog quiet test against Windows jitter (TRA-2028) ([#1427](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1427))

## [3.34.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.1...v3.34.2) (2026-09-27)


### Bug Fixes

* **daemon:** document /health vs /api/projects status semantics, add resident flag ([#1416](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1416))
* **daemon:** gate proxy-send rescue on daemon liveness, attribute fallback lines (TRA-1997) ([#1418](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1418))
* **db:** materialize heritage edges, kill findImplementors LIKE scan (TRA-2002) ([#1420](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1420))
* **registry:** treat Claude scratch-workspaces as ephemeral project roots (TRA-1999) ([#1419](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1419))
* **stdio:** reindex on fresh projects no longer hits readonly snapshot (TRA-1988) ([#1413](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1413))


### Documentation


## [3.34.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.34.0...v3.34.1) (2026-09-27)


### Bug Fixes

* **ci:** gate GEO live battery via env, secrets unavailable in steps.if (TRA-1986) ([#1412](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1412))


### Documentation


## [3.34.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.33.0...v3.34.0) (2026-09-26)


### Features

* **clients:** per-file project configs, prompts card, Multica agents (TRA-1933) ([#1411](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1411))
* **lab:** Benchmark Lab — measured arm runs in daemon and app (TRA-1951) ([#1403](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1403))
* **mcp:** per-client trace-mcp removal in CLI and app (TRA-1932) ([#1396](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1396))
* **seo:** GEO-battery for AI-answer visibility, baseline 2026-09-25 (TRA-1947) ([#1401](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1401))


### Bug Fixes

* **indexer:** edges-driven file-projection joins + cross-thread stall watchdog (TRA-1957) ([#1406](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1406))
* **launcher:** repoint healthy legacy symlink that misses current shim (TRA-1964) ([#1408](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1408))
* **postinstall:** never downgrade live daemon from stale installs (TRA-1963) ([#1407](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1407))


### Documentation

* **vs:** batch 1 — ast-grep, Continue, Aider head-to-heads (TRA-1948) ([#1400](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1400))
* **vs:** batch 2 — Cody, ripwire, IDE-context head-to-heads (TRA-1948) ([#1410](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1410))

## [3.33.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.32.0...v3.33.0) (2026-09-25)


### Features

* **gc:** TTL sweep for top-level orphan index DBs (TRA-1908) ([#1384](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1384))
* **mcp:** drop deprecated Gemini CLI client, keep Antigravity (TRA-1931) ([#1395](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1395))


### Bug Fixes

* **daemon:** recover from SQLITE_CORRUPT_VTAB + guard bulk-index window (TRA-1923) ([#1392](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1392))
* **daemon:** sync exit breadcrumb + SIGHUP handler so no death is silent (TRA-1911) ([#1387](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1387))
* **indexer:** always re-probe binary head instead of size+mtime negative cache (TRA-1919) ([#1391](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1391))
* **indexer:** drop SQLite sidecars before stat/read, silence ENOENT race (TRA-1943) ([#1399](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1399))
* **indexer:** negative cache for oversized/binary hot reindex loop (TRA-1912) ([#1388](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1388))
* **index:** isolate branch-diverged same-remote checkouts from the shared DB (TRA-1916) ([#1390](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1390))
* **proxy:** log worktree sharing + lock serve/proxy root parity (TRA-1915) ([#1389](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1389))


### Documentation


## [3.32.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.31.5...v3.32.0) (2026-09-24)


### Features

* **config:** auto_register mode + exclude for throwaway checkouts (TRA-1881) ([#1377](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1377))
* **health:** always report embedding coverage in get_index_health (TRA-1904) ([#1382](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1382))


### Bug Fixes

* **indexer:** skip ts-calls edges with nodes deleted mid-pass (TRA-1902) ([#1381](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1381))
* **remove:** keep shared dbPath on remove (TRA-1887) ([#1379](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1379))
* **security:** keep .env secret values out of search_text and rename non-code scan (TRA-1890) ([#1376](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1376))
* **security:** redact .env values in search_text, pack-context, non-code-scanner (TRA-1889) ([#1375](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1375))


### Documentation

* **skills:** route env discovery through get_env_vars, guard prose (TRA-1883) ([#1374](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1374))

## [3.31.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.31.4...v3.31.5) (2026-09-24)


### Bug Fixes

* **activity:** journal every dispatch path and warn on journal silence (TRA-1868) ([#1370](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1370))
* **daemon:** keep multi-root families co-resident and wake unloaded descendants (TRA-1863) ([#1366](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1366))
* **index:** delete whole DB family + sweep stem-less WAL/SHM orphans (TRA-1864) ([#1367](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1367))


### Documentation


## [3.31.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.31.3...v3.31.4) (2026-09-23)


### Bug Fixes

* **daemon:** bound wedged native watcher calls so startup cannot stall in indexing (TRA-1843) ([#1359](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1359))
* **daemon:** slice warmup wait, bail on stalled startup (TRA-1844) ([#1360](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1360))
* **db,indexer:** slow-SQL guard + index-friendly workspace preload (TRA-1834) ([#1352](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1352))
* **graph:** omit service topology without source endpoints (TRA-1748) ([#1327](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1327))
* **indexer,db:** chunk unbounded SQLite IN lists past variable/arg ceilings (TRA-1005) ([#1324](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1324))
* **indexer:** dedupe File too large warn per path (TRA-1841) ([#1357](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1357))
* **init:** scope-aware hermes guard (TRA-1014) ([#1325](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1325))
* reconcile deleted files in subproject indexes (TRA-1746) ([#1329](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1329))
* **security:** confine mutating-tool writes to project root (TRA-1848) ([#1361](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1361))


### Performance

* **tools:** trim fattest tool descriptions, restore schema-budget headroom (TRA-1842) ([#1358](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1358))


### Documentation

* **daemon:** record daemon-as-default decision at auto_spawn_daemon sites (TRA-1832) ([#1353](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1353))


### Tests

* **daemon:** replace snapshot wall-clock budget with causal ordering assert (TRA-1146) ([#1321](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1321))
* **windows:** harden shutdown-abort + ancestor-watcher timing flakes (TRA-1854) ([#1363](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1363))
* **windows:** harden timing-flake trio from TRA-1839 ([#1355](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1355))


### Chores

* **bench:** response-tokens re-measure at 3.31.0 (TRA-1774) ([#1316](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1316))


### CI/CD

* **pr:** fail PRs whose squash message release-please cannot parse (TRA-1039) ([#1326](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1326))
* **release:** migrate SBOM job to async generate-report flow (TRA-908) ([#1320](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1320))

## [3.31.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.31.2...v3.31.3) (2026-09-22)


### Bug Fixes

* **ai:** quiet L50 noise when embedding provider is down at startup (TRA-1798) ([#1341](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1341))
* **daemon,indexer:** refuse ephemeral daemon installs, fail loud on deleted trees (TRA-1807) ([#1343](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1343))
* **guard:** session-aware fallback for unresolvable MCP sessions (TRA-1791) ([#1347](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1347))
* **indexer:** time-slice bulk persist/extract/reconcile + daemon event-loop lag monitor (TRA-1828) ([#1350](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1350))
* **indexer:** time-slice heavy edge-resolution passes so /health stays answerable (TRA-1764) ([#1312](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1312))
* **launcher:** skip ephemeral/tmp roots in pkg-roots, prune dead entries (TRA-1811) ([#1344](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1344))

## [3.31.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.31.1...v3.31.2) (2026-09-21)


### Bug Fixes

* **app:** manual MCP setup hints name the launcher shim, not PATH binary (TRA-1109) ([#1322](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1322))
* **daemon,indexer:** bound daemon shutdown within its 20s deadline (TRA-1017) ([#1328](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1328))
* **graph:** keep Live through drag gestures, overlay inspector without canvas resize (TRA-1783) ([#1337](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1337))
* **memory:** scope Sessions tab to requested project (TRA-1065) ([#1323](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1323))
* **scale:** close non-leading-spread hole in min/max gate (TRA-981) ([#1336](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1336))


### Documentation

* **site:** tell the truth about who runs tweakcc (TRA-979) ([#1319](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1319))

## [3.31.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.31.0...v3.31.1) (2026-09-21)


### Bug Fixes

* **ci:** raise MCP-registry publish timeout above npm wait loop (TRA-1756) ([#1308](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1308))
* **daemon:** count deferred reconcile + bulk indexing in projects_indexing (TRA-1763) ([#1311](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1311))
* **daemon:** stop rescanning deleted roots, report missing in health (TRA-1715) ([#1290](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1290))
* **gc:** sweep ephemeral watcher snapshots, log ephemeral sweep (TRA-1714) ([#1289](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1289))
* **graph:** stabilize zoom gestures and deduplicate hover labels (TRA-1767) ([#1314](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1314))
* **indexer,daemon:** dedup identical language-plugin failures, skip ephemeral roots on update reindex (TRA-1768) ([#1315](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1315))
* **indexer:** purge stale electron cross-file edges on handler/listener removal (TRA-1780) ([#1318](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1318))
* **indexer:** yield between framework edge passes so /health stays answerable (TRA-922) ([#1302](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1302))


### Performance

* **indexer:** scope-aware Pass 2 remainder — electron channel cache, file-projection UNION, ts import-map narrowing (TRA-1729) ([#1313](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1313))

## [3.31.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.30.1...v3.31.0) (2026-09-20)


### Features

* **graph:** dependency navigation, safe tooltips, and monorepo deduplication (TRA-1745) ([#1303](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1303))


### Bug Fixes

* **observation-pack:** compact/legacy ranking parity under budget + bench depth args (TRA-1728) ([#1307](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1307))

## [3.30.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.30.0...v3.30.1) (2026-09-20)


### Bug Fixes

* **daemon:** drain in-flight pipeline work before closing DBs on SIGTERM (TRA-1752) ([#1306](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1306))
* **daemon:** stop relay pinning projects + honest sweep accounting (TRA-1738) ([#1301](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1301))
* **graph:** auto-fit frames point cloud, not simulation space (TRA-1741) ([#1299](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1299))
* **guard:** canonicalize consultation marker keys + root-aware errors (TRA-1737) ([#1305](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1305))
* **observation-pack:** Reviewer C follow-ups from [#1285](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1285) + economics branch coverage (TRA-1700, TRA-1703) ([#1296](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1296))


### Performance

* **indexer:** share workspace plugin detection + throttle ANALYZE (TRA-1543) ([#1304](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1304))


### Documentation

* **distribution:** record TRA-1732 alternative-query venue checks (no submissions) ([#1295](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1295))
* **seo:** jcodemunch on-page + CTR descriptions + internal links + visible breadcrumbs (TRA-1731) ([#1298](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1298))
* **seo:** on-page + CTR for comparisons, configuration, vs/jcodemunch (TRA-1734) ([#1297](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1297))

## [3.30.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.29.0...v3.30.0) (2026-09-20)


### Features

* **clients:** Zed writer, detect, status and UI row (TRA-1658) ([#1277](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1277))
* **daemon:** single-daemon audit, doctor process inventory, stop sweep (TRA-1607) ([#1284](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1284))
* **diagnostics:** evidence-preserving reducer for long outputs (TRA-1702) ([#1291](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1291))
* **observation-pack:** paged recall for get_change_impact (TRA-1700) ([#1285](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1285))
* **refactoring:** then_validate fused validation for mutating tools (TRA-1701) ([#1288](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1288))
* **session:** economic compaction gate for session memory (TRA-1703) ([#1292](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1292))


### Performance

* **onnx,daemon:** ORT mem-pattern tuning + watcher dedup by root (TRA-1608) ([#1286](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1286))


### Documentation

* **measurements:** mark response_tokens historical — measured at 3.23.2, stale since 3.30.0 (TRA-1723) ([#1294](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1294))

## [3.29.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.28.0...v3.29.0) (2026-09-19)


### Features

* **clients,savings,app:** close the value loop from the app — one-click PreToolUse redirect + honest Savings (TRA-1698) ([#1283](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1283))
* **clients:** MiniMax Code writer, detect, status and UI row (TRA-1670) ([#1274](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1274))
* **memory:** one-shot mine CTA and automining flag in Memory empty states (TRA-1689) ([#1281](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1281))
* **overview:** expose security findings list via REST + Overview section (TRA-1675) ([#1279](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1279))


### Bug Fixes

* **daemon:** register endpoint full reindex in stop drain + stopping gate (TRA-1674) ([#1278](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1278))
* **debt:** absolute churn signal + recalibrated A/B cutoffs (TRA-1671) ([#1273](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1273))
* **indexer,app:** surface silent max_files truncation (TRA-1664) ([#1271](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1271))
* **indexer:** EnvIndexer respects descendant excludes and gitignore (TRA-1666) ([#1269](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1269))
* **indexer:** reconcile-storm backoff and run-artifact default excludes (TRA-1665) ([#1270](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1270))
* **quality:** skip PHP __construct DI and empty boilerplate in empty_function (TRA-1672) ([#1275](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1275))


### Documentation


## [3.28.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.27.1...v3.28.0) (2026-09-18)


### Features

* **app,cli:** per-client restart-to-pickup hint after MCP client update (TRA-1647) ([#1267](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1267))
* **clients:** codex TOML drift parity, project-layer guide and tests (TRA-1657) ([#1266](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1266))
* **daemon:** sweep-eligibility observability in vitals (TRA-1625) ([#1250](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1250))
* **init:** add Gemini CLI MCP client support (TRA-1659) ([#1265](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1265))


### Bug Fixes

* **app:** blocked Claude Desktop write opens a sheet with the quit-and-retry steps (TRA-1645) ([#1258](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1258))
* **app:** overview shows not-registered empty state instead of eternal load error (TRA-1643) ([#1257](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1257))
* **daemon:** reap MCP sessions idle &gt;1h so dead clients stop pinning projects (TRA-1627) ([#1251](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1251))
* **errors:** missing target returns VALIDATION_ERROR, not echoable NOT_FOUND (TRA-1633) ([#1254](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1254))
* **indexer:** skip directories instead of erroring (TRA-1649) ([#1259](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1259))
* **navigation:** accept absolute paths and kind-less symbol ids (TRA-1660) ([#1268](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1268))
* **notebook:** friendly state for unregistered projects instead of raw daemon JSON (TRA-1642) ([#1256](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1256))


### Documentation



### Tests

* **e2e:** umbrella indexing lifecycle + unload/reload + watcher-dir regressions ([#1260](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1260))


### CI/CD

* **release:** retry gh release upload with backoff, fail loudly when npm is skipped (TRA-1628) ([#1253](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1253))

## [3.27.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.27.0...v3.27.1) (2026-09-17)


### Bug Fixes

* **memory:** FTS5-escape memory search; gate mined fragments + low-quality sweep (TRA-1619) ([#1247](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1247))

## [3.27.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.26.3...v3.27.0) (2026-09-17)


### Features

* **daemon:** fallback-storm guard — adaptive proxy timeout + cross-process index mutex + fallback counter (TRA-1605) ([#1246](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1246))


### Bug Fixes

* **daemon:** drain and gate single-file reindexes across stopProject (TRA-1553) ([#1241](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1241))


### Performance

* **indexer:** per-pass resolve-context memo + tailwind read gate (TRA-1602) ([#1245](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1245))


### Documentation



### Tests

* **windows:** quarantine timing flakes on loaded CI runners (TRA-1579) ([#1244](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1244))

## [3.26.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.26.2...v3.26.3) (2026-09-16)


### Performance

* **parser:** per-file tree-sitter cache + incremental reparse in watcher (TRA-1577) ([#1237](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1237))
* **weak:** weak-profile stand + full vs low-power numbers (TRA-1578) ([#1236](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1236))


### Documentation


## [3.26.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.26.1...v3.26.2) (2026-09-16)


### Bug Fixes

* **ci:** bound Windows prompt-hook decisions search at 10s, quarantined retries for wall-clock flakes (TRA-1571) ([#1230](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1230))
* **ci:** Windows timeout budget for SQLite-heavy suites, refresh stale sitemap (TRA-1513) ([#1211](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1211))
* **cli:** handle clack cancel symbol for @clack/prompts 1.8 compat (TRA-1558) ([#1227](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1227))


### Performance

* **ai:** ONNX q8 default + true batching for embedBatch (TRA-1538) ([#1220](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1220))
* **db:** FTS trigram-merge + SQLite pragmas audit (TRA-1541) ([#1224](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1224))
* **embeddings:** eval MiniLM vs e5-small vs bge-m3, E5 prefix plumbing (TRA-1539) ([#1231](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1231))
* **indexer:** shared decode + adaptive worker pool (TRA-1537) ([#1222](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1222))
* **indexer:** watcher since-query + git fast-path for incremental discovery (TRA-1576) ([#1234](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1234))
* **parser:** tree-sitter-wasm 2.0.1, full warmup coverage, tree.edit() prototype (TRA-1540) ([#1233](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1233))


### Documentation

* **config:** record the daemon-default decision at auto_spawn_daemon (TRA-1509) ([#1208](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1208))
* **perf:** TRA-1392 startup+size pass at 3.25.1 — no regressions, first_content 89 -&gt; 82ms ([#1214](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1214))
* **sitemap:** refresh lastmod to 2026-09-16 for 14 pages (TRA-1569) ([#1228](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1228))
* **vs:** add /vs/narsil-mcp comparison page and profile CCG competitor (TRA-1234) ([#1163](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1163))


### Chores

* **deps:** fix 2 open Dependabot alerts via pnpm overrides (TRA-1559) ([#1226](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1226))

## [3.26.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.26.0...v3.26.1) (2026-09-15)


### Bug Fixes

* **ux:** name empty root + relay hint in health/empty-hints (TRA-1534) ([#1219](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1219))


### Performance

* **app:** startup-only baseline pass at 3.25.1, no regression (TRA-1347) ([#1215](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1215))
* **indexer:** skip unchanged files before extract dispatch (TRA-1536) ([#1221](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1221))


### Chores

* **deps:** pin tree-sitter-wasm to 1.1.6, take web-tree-sitter 0.27.0 (TRA-1513) ([#1210](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1210))

## [3.26.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.25.1...v3.26.0) (2026-09-15)


### Features

* **indexer:** Lua cross-file require import edge resolver (TRA-1332) ([#1185](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1185))


### Bug Fixes

* **analytics:** book measured tokens in agent-for-indexed, cap savings pct at 100 (TRA-1514) ([#1213](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1213))


### Documentation


## [3.25.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.25.0...v3.25.1) (2026-09-14)


### Bug Fixes

* **analytics,server:** strip execution schema tax, clean poisoned analytics targets, and eliminate false positives in optimization rules (TRA-1350) ([#1191](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1191))
* detect active model for savings and resolve CLAUDE.md drift false positives (TRA-1063) ([#1183](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1183))
* **presets:** add get_untested_symbols to dev preset and audit per-role telemetry (TRA-1366) ([#1194](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1194))


### Documentation

* **seo:** GSC crawl record (homepage recrawled, 24 indexed, +2 discovered), GitNexus link mesh, and Narsil-MCP/Graft deep-dives (TRA-1365) ([#1195](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1195))
* **seo:** GSC crawl record 24 indexed (+2 /vs/ pages), privacy discovery links, and code-graph-mcp ecosystem expansion (TRA-1346) ([#1190](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1190))
* **vs:** add /vs/gitnexus comparison, deep-dive grafel, and update competitor stars (TRA-1361) ([#1193](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1193))


### Tests

* **db:** add comprehensive unit tests for GraphRepository (TRA-1334) ([#1187](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1187))

## [3.25.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.24.0...v3.25.0) (2026-09-09)


### Features

* **cli:** expose blast radius and impact analysis via CLI (TRA-1252) ([#1172](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1172))
* **indexer:** Elixir cross-file import edge resolver and multi-alias expansion (TRA-1227) ([#1162](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1162))
* **plugin:** support @opentelemetry/api for agentic workflows tracing (TRA-1264) ([#1178](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1178))
* **quality:** add get_diagnostics tool to map compiler errors to AST symbols (TRA-1222) ([#1181](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1181))


### Bug Fixes

* **daemon:** heal 0-byte WAL, prevent constructor fd leaks, and fix session refcount leaks (TRA-1233) ([#1165](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1165))
* **docs:** quality-gates defaults, benchmark scenarios, OpenCode client, and test references (TRA-1236) ([#1173](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1173))
* **launcher,updater,cli:** pnpm prefix probing, auto-update lock, and state hygiene sweeps (TRA-1259) ([#1177](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1177))
* **launcher:** multi-version node resolution and client drift healing (TRA-1266) ([#1179](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1179))
* **launcher:** prevent app runtime pairing with incompatible external npm CLI (TRA-1249) ([#1171](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1171))
* **savings:** align savings-report o200k_base count claim with runtime tokenizer reality (TRA-1263) ([#1176](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1176))


### Documentation

* **comparisons:** profile two peers at source, update competitor star counts (TRA-1283) ([#1182](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1182))


### Tests

* **db:** add unit tests for AnalyticsRepository (TRA-1229) ([#1166](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1166))

## [3.24.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.23.2...v3.24.0) (2026-09-08)


### Features

* **app:** auto-growing highlighted json editor and unified theme segmented control (TRA-1066) ([#1141](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1141))
* **client:** opencode client profile, auto-config in init, and neutral tool routing in AGENTS.md (TRA-1204) ([#1150](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1150))
* **context-bundle:** declare a body the budget refused, instead of a bare signature (TRA-1144) ([#1114](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1114))
* **server:** antigravity client profile with host tool retargeting and search suppression (TRA-1216) ([#1153](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1153))


### Bug Fixes

* **analytics,security:** fix bash target_file extraction and root path traversal false-alarm ([#1134](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1134))
* **app:** "Get help" opens a prefilled issue form, not a closed-issue list (TRA-1155) ([#1121](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1121))
* **app:** disambiguate Open/Re-index/Remove aria-labels too (TRA-1058) ([#1123](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1123))
* **cli:** sort recently changed files by mtime_ms DESC NULLS LAST (TRA-1069) ([#1147](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1147))
* **dashboard:** a real grade needs a real sample size (TRA-1057) ([#1124](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1124))
* **docs:** register foreign audit paths, add test-quiet runner, refresh llms-full (TRA-1226) ([#1160](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1160))
* **i18n:** macOS Tahoe terminology and layout fixes for German and Japanese (TRA-1220) ([#1157](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1157))
* **init:** detect and heal drifted Codex MCP launcher path and dynamic home paths (TRA-1224) ([#1161](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1161))
* **launcher,config:** support CRLF in launcher and prune dangerous state directories (TRA-1197) ([#1137](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1137))
* **launcher,gc:** sweep stale session artifacts in softGcSweep and support --preset variations in proxy fast path (TRA-1218) ([#1155](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1155))
* **launcher:** keep the legacy shim path delegating so upgrades reach it ([#1125](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1125))
* **launcher:** resolve probe candidates across candidate homes under isolated HOME (TRA-1206) ([#1145](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1145))
* **launcher:** self-locate state home under isolated HOME and survive update swap window (TRA-1190) ([#1136](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1136))
* **launcher:** survive an MCP client spawned without HOME (TRA-1163) ([#1128](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1128))
* **memory:** ensure mined decision titles are complete statements and preserve wording (TRA-1056) ([#1140](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1140))
* **presets:** compose navigation primitives floor, and account for meta-tools (TRA-1162) ([#1131](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1131))
* **quality:** filter parameter properties from empty_function, ignore backtick TODO tags, and filter DOCTYPE/placeholder/local URLs (TRA-1070) ([#1151](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1151))
* **registry,dangerous-root:** preserve shared index DB and protect state subdirs (TRA-1197) ([#1138](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1138))
* **router:** drop late backend responses for non-pending ids and detach before error synthesis (TRA-1200, TRA-1149) ([#1143](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1143))
* **sweep:** collect leaked tmp symlinks, and bound the shim header read ([#1127](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1127))


### Performance

* **app:** lazy-load GraphExplorerGPU to drop 702KB cosmos chunk from eager startup (TRA-1185) ([#1133](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1133))
* **tools:** shape get_plugin_registry, price field tail, and update response-token benchmark (TRA-1159) ([#1154](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1154))


### Documentation

* **comparisons:** audit what the field measures besides tokens ([#1104](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1104))
* **comparisons:** profile two peers at source, add the benchmark-method gap (TRA-1019) ([#1022](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1022))
* **comparisons:** update competitor star counts and verification pass log (2026-09-08) ([#1158](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1158))
* **seo:** internal link graph reinforcement, GSC 09-08 12:00 UTC crawl record, and /tools-index discovery integration (TRA-1207) ([#1149](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1149))
* **seo:** internal linking overhaul across 11 /vs/ pages, ecosystem expansion in /code-graph-mcp, and GSC 09-08 crawl record (TRA-1184) ([#1132](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1132))
* **vs:** add /vs/jcodemunch comparison page and profile competitor (TRA-1153) ([#1120](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1120))
* **vs:** add /vs/tokensave comparison page and profile competitor (TRA-1166) ([#1130](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1130))


### Tests

* **bench:** add state_patch arm to recall A/B benchmark (TRA-1124) ([#1142](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1142))
* **launcher:** fix test isolation on runners with system node (TRA-1199) ([#1139](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1139))
* **launcher:** force candidate home probing in hostile identity injection test (TRA-1206) ([#1148](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1148))

## [3.23.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.23.1...v3.23.2) (2026-09-07)


### Bug Fixes

* **workspace:** dead registry rows aren't projects (TRA-1054/1057/1077)


### Documentation

* **perf:** measure what the missing changed-symbol bodies are, and what recovering them costs ([#1117](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1117))

## [3.23.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.23.0...v3.23.1) (2026-09-07)


### Bug Fixes

* **app:** drop the false role=grid on the projects list (TRA-1108) ([#1110](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1110))


### Performance

* **context-bundle:** stop shipping the same bytes twice (TRA-1141) ([#1107](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1107))

## [3.23.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.22.0...v3.23.0) (2026-09-07)


### Features

* **docs:** rebalance the row lockup — icon +16%, word -16% (TRA-780) ([#1036](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1036))
* **doctor:** answer 'what would serve index from here' first (TRA-1087) ([#1060](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1060))
* notice the user when the daemon auto-registers a project root ([#936](https://github.com/nikolai-vysotskyi/trace-mcp/issues/936)) ([#1068](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1068))
* **quality:** CI structural gate + release threshold check for context-bundle quality (TRA-1100) ([#1106](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1106))
* **server:** say what the server is in serverInfo (TRA-1119) ([#1084](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1084))
* show the user how much token spend trace-mcp gave back (TRA-1091) ([#1064](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1064))


### Bug Fixes

* **activity:** keep tool-call history on disk so the tab stops reading zero (TRA-1071) ([#1111](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1111))
* **activity:** stop cross-project filter leak and contradictory empty state (TRA-1055) ([#1074](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1074))
* **analysis:** label communities in the Graph tab, not just detect_communities ([#1054](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1054))
* **analysis:** make community labels unique across communities ([#1052](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1052))
* **analytics:** stop reporting stale:false when project freshness is unknown (TRA-1072) ([#1073](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1073))
* **app:** contract-test daemon wire responses; fix pagerank/hotspot/search/get_symbol field drift ([#1055](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1055))
* **app:** disambiguate identically-named projects in Recent/Quick Open (TRA-1058) ([#1050](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1050))
* **context-bundle:** restore symbol bodies under ESM, correct the PR-context figure to 70.5% ([#1066](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1066))
* **daemon:** gate watcher rescans by parallel_initial_index (TRA-1138) ([#1102](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1102))
* **daemon:** lazy-load idle-unloaded projects over HTTP, reconcile status periodically (TRA-1052, TRA-1067) ([#1053](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1053))
* **daemon:** stop /health starvation scaling with the number of indexing projects (TRA-1127) ([#1094](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1094))
* **daemon:** stop reporting a busy daemon as idle, and name the idle RSS ceiling (TRA-1125) ([#1092](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1092))
* **docs:** anchor every count claim to counts.yml, not the registry ([#1061](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1061))
* **guard:** find the heartbeat sentinel from a subdirectory (TRA-1088) ([#1062](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1062))
* **guard:** match shared ancestors across the macOS /private symlink ([#1065](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1065))
* **indexer:** normalize backslash paths in indexFiles/deleteFiles on Windows (TRA-1045) ([#1041](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1041))
* **indexer:** resolve C# using-directive imports (TRA-1027) ([#1028](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1028))
* **indexer:** resolve Kotlin imports, the next language after C# (TRA-451) ([#1039](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1039))
* **init:** pin the tweakcc npx spec and stop detection from installing it (TRA-1133) ([#1099](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1099))
* **launcher:** require a non-empty cli.js before exec (TRA-1132) ([#1097](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1097))
* **launcher:** verify the configured node still runs on every start (TRA-1040) ([#1038](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1038))
* **proxy:** never let a failed local fallback orphan the client handshake ([#1116](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1116))
* **quality:** reject stale spans in get_changed_symbols/compare_branches ([#1049](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1049))
* **registry:** route unregistered one-shot workdirs at the ephemeral index dir (TRA-1136) ([#1101](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1101))
* **registry:** sweep a dead one-shot workdir without the 7-day grace ([#1071](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1071))
* **router:** promote to local mode when a proxy send fails (TRA-1080) ([#1056](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1056))
* **tests:** raise dashboard-routes beforeAll hook timeout for Windows CI ([#1057](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1057))


### Performance

* **dashboard:** serve /api/dashboard/projects from cache, compute in background (TRA-1053) ([#1051](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1051))
* **find_usages:** cap the response tail, and price the tool from a basket (TRA-1049) ([#1045](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1045))
* **register_edit:** stop re-reporting duplicates the edit did not introduce (TRA-1098) ([#1069](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1069))


### Documentation

* **benchmarks:** what share of a subscription can trace-mcp actually save ([#1046](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1046))
* **contributing:** require screen-to-code path for UI defect fixes ([#1072](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1072))
* **language-matrix:** measure import resolution depth per language on real repos (TRA-1145) ([#1109](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1109))
* **perf:** reprice register_edit from the frame, 345 → 219 tokens (TRA-1107) ([#1087](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1087))
* **perf:** republish PR-context coverage under the corrected readability metric ([#1112](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1112))
* **roadmap:** 2026-09-07 revision — the quality arm missed, and it reorders the roadmap ([#1063](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1063))
* **security:** record standing verdicts for js/log-injection and the registry.ts key-write pair ([#1096](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1096))
* **seo:** add /code-graph-mcp landing page and record 09-07 GSC crawl findings (TRA-1083) ([#1058](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1058))
* **seo:** integrate SocratiCode into /code-graph-mcp, carry quality half, and record 09-07 16:00 GSC crawl (TRA-1139) ([#1105](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1105))
* **site:** carry the quality half in the homepage hero, and drop the locality absolutes (TRA-1122) ([#1090](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1090))
* **site:** stop setting the hero's quality evidence as fine print (TRA-1143) ([#1108](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1108))
* stop claiming 100% local, and never publish the saving without the quality half (TRA-1013) ([#1088](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1088))
* **vs:** add /vs/socraticode comparison page and profile competitor (TRA-1114) ([#1085](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1085))
* **vs:** add trace-mcp vs code-review-graph comparison page (TRA-1001) ([#1040](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1040))
* **vs:** head-to-head page for CodeGraphContext, refresh its facts (TRA-1034) ([#1034](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1034))


### Tests

* **bench:** a SKILL.state A/B whose arms can fail — and one does (TRA-1115) ([#1091](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1091))
* **daemon:** close the guard's SQLite handles so Windows can clean up (TRA-1127) ([#1100](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1100))
* **daemon:** unflake the /health starvation guard — compare p99, not max (TRA-1127) ([#1098](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1098))
* **dashboard-routes:** seed in one transaction instead of 2000 commits (TRA-1104) ([#1070](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1070))
* **db:** cover DomainRepository (TRA-1111) ([#1080](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1080))
* **hooks:** raise hook subprocess timeouts 5s -&gt; 30s (TRA-1117) ([#1081](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1081))
* **launcher:** cover the daemon-aware proxy routing (TRA-1050) ([#1044](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1044))
* **proxy:** guard the daemon-death rescue against the built bundle (TRA-1112) ([#1082](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1082))
* **proxy:** wait for the child to exit before removing its sandbox ([#1103](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1103))
* stop subproject-clone ref test from doing a real git clone ([#1083](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1083))


### CI/CD

* run cross-platform tests on any PR touching shipped code (TRA-1048) ([#1043](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1043))

## [3.22.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.21.0...v3.22.0) (2026-09-06)


### Features

* **docs:** the mark and the wordmark as two generated lockups (TRA-780) ([#1029](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1029))


### Bug Fixes

* **app:** give macOS back its dock margin, the icon shipped a fifth too big (TRA-780) ([#1032](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1032))


### Documentation


## [3.21.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.20.0...v3.21.0) (2026-09-06)


### Features

* **daemon:** thin proxy entrypoint cuts connected-session RSS ~175MB→~73MB (TRA-970) ([#1003](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1003))
* **guard:** nudge long sessions into the StateEngine loop (TRA-763) ([#1010](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1010))
* **tools:** verify an existing document against the index (TRA-1023) ([#1027](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1027))


### Bug Fixes

* **launcher:** recover node and cli.js from the app bundle (TRA-996) ([#1011](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1011))
* **postinstall:** stop the daemon only when a new binary was installed (TRA-1015) ([#1020](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1020))


### Documentation

* code graph mcp cluster — landing-target decision, depgraph.ai facts, tracked query set ([#1026](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1026))
* **perf:** generate the per-tool response-token table instead of typing it (TRA-1020) ([#1023](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1023))
* **seo:** link `tools-reference.html` to MCP tracing, record the TRA-1025 re-derivation ([#1025](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1025))


### Tests

* **bench:** measure PR-review quality, not just tokens (TRA-568) ([#1017](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1017))
* **launcher:** a read-only state home must not cost the session (TRA-1016) ([#1021](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1021))
* **launcher:** cover concurrent client starts on the probe+heal path (TRA-1029) ([#1031](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1031))
* **tools:** gate read-only tool output determinism (TRA-858) ([#1015](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1015))


### CI/CD

* cache pnpm activation via corepack instead of re-downloading per job ([#1014](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1014))

## [3.20.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.19.0...v3.20.0) (2026-09-06)


### Features

* **doctor:** validate the launcher path clients actually spawn ([#988](https://github.com/nikolai-vysotskyi/trace-mcp/issues/988))
* **telemetry:** privacy page, first-run disclosure notice, config opt-out ([#992](https://github.com/nikolai-vysotskyi/trace-mcp/issues/992))


### Bug Fixes

* **app:** every Clients row names its own state (TRA-479) ([#1000](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1000))
* **config:** cap unregistered project sections in .config.json (TRA-706) ([#985](https://github.com/nikolai-vysotskyi/trace-mcp/issues/985))
* **indexer:** resolve Astro/Svelte imports, no new pass needed (TRA-451) ([#993](https://github.com/nikolai-vysotskyi/trace-mcp/issues/993))
* **indexer:** scale ExtractPool to zero within 60s of daemon idle (TRA-971) ([#999](https://github.com/nikolai-vysotskyi/trace-mcp/issues/999))
* **launcher:** name control-plane tmp files so the orphan sweeper collects them (TRA-982) ([#1004](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1004))
* **quality:** index the metadata-existence checks in antipatterns.ts (TRA-940) ([#959](https://github.com/nikolai-vysotskyi/trace-mcp/issues/959))
* **registry:** classify &lt;tmp&gt;/multica-task-&lt;id&gt; checkouts as ephemeral (TRA-992) ([#1007](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1007))
* **search:** exclude synthetic module-body pseudo-symbols on every retrieval path (TRA-985) ([#1006](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1006))
* **search:** reduce instead of spreading the FTS result set ([#957](https://github.com/nikolai-vysotskyi/trace-mcp/issues/957)) ([#976](https://github.com/nikolai-vysotskyi/trace-mcp/issues/976))
* **seo:** let the sitemap generator advance lastmod as soon as git does ([#1009](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1009))
* **server:** stop an orphaned server spinning forever on a dead log pipe (TRA-921) ([#986](https://github.com/nikolai-vysotskyi/trace-mcp/issues/986))
* **test:** bump testTimeout in onnx.test.ts past cold-import contention (TRA-961) ([#995](https://github.com/nikolai-vysotskyi/trace-mcp/issues/995))


### Performance

* **bench:** add session-scaling benchmark harness and v3.18.0 baseline (TRA-931) ([#956](https://github.com/nikolai-vysotskyi/trace-mcp/issues/956))
* **bench:** register a sampling frame before measuring response tokens (TRA-993) ([#1008](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1008))
* **daemon:** serve first requests from the index snapshot before the daemon handshake (TRA-948) ([#1001](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1001))
* **graph:** stop the per-file symbol N+1 in the daemon's graph build (TRA-651) ([#1002](https://github.com/nikolai-vysotskyi/trace-mcp/issues/1002))
* **indexer:** measure indexing throughput by stage before optimizing (TRA-936) ([#968](https://github.com/nikolai-vysotskyi/trace-mcp/issues/968))


### Documentation

* **app:** make electron-cdp's header describe the flags it actually has ([#994](https://github.com/nikolai-vysotskyi/trace-mcp/issues/994))
* lead with the claim, not the mechanism (TRA-918) ([#983](https://github.com/nikolai-vysotskyi/trace-mcp/issues/983))
* **registry:** drop the tool count from the server.json storefront (TRA-761) ([#987](https://github.com/nikolai-vysotskyi/trace-mcp/issues/987))
* **seo:** retarget the comparisons hub at the Serena/Repomix query cluster ([#984](https://github.com/nikolai-vysotskyi/trace-mcp/issues/984))
* **seo:** route `mcp tracing` impressions to /telemetry.html (TRA-974) ([#990](https://github.com/nikolai-vysotskyi/trace-mcp/issues/990))
* **site:** give door 2 a page — what `trace init` installs (TRA-919) ([#998](https://github.com/nikolai-vysotskyi/trace-mcp/issues/998))


### Tests

* **logs:** pin the rotation ceiling on every log under ~/.trace (TRA-707) ([#996](https://github.com/nikolai-vysotskyi/trace-mcp/issues/996))
* **scale:** run the real tools against a 150k-symbol index (TRA-977) ([#997](https://github.com/nikolai-vysotskyi/trace-mcp/issues/997))

## [3.19.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.18.0...v3.19.0) (2026-09-05)


### Features

* **app:** ship the reworked icon and retire the bitmap generator (TRA-780) ([#949](https://github.com/nikolai-vysotskyi/trace-mcp/issues/949))


### Bug Fixes

* **app:** a KPI baseline needs an age, and its caption has to keep one (TRA-960) ([#974](https://github.com/nikolai-vysotskyi/trace-mcp/issues/974))
* **app:** tell a busy daemon from a missing one (TRA-939) ([#963](https://github.com/nikolai-vysotskyi/trace-mcp/issues/963))
* **app:** the Chinese guard card stops calling itself two names (TRA-953) ([#975](https://github.com/nikolai-vysotskyi/trace-mcp/issues/975))
* **app:** the Index card states one condition, not two (TRA-964) ([#980](https://github.com/nikolai-vysotskyi/trace-mcp/issues/980))
* **daemon:** share TopologyStore/DecisionStore/StateEngine across the whole daemon, not per project ([#954](https://github.com/nikolai-vysotskyi/trace-mcp/issues/954))
* **daemon:** stop a running daemon from overriding the session's preset (TRA-951) ([#967](https://github.com/nikolai-vysotskyi/trace-mcp/issues/967))
* **indexer:** index the metadata-existence checks in edge resolvers ([#952](https://github.com/nikolai-vysotskyi/trace-mcp/issues/952))
* **indexer:** stop rebuilding the TS/JS call-edge universe with an N+1 per symbol (TRA-923) ([#961](https://github.com/nikolai-vysotskyi/trace-mcp/issues/961))
* **launcher:** reprobe past an app runtime shim whose target is gone ([#982](https://github.com/nikolai-vysotskyi/trace-mcp/issues/982))
* **server:** scope instructions to the session's advertised tool surface ([#947](https://github.com/nikolai-vysotskyi/trace-mcp/issues/947))
* **tools:** publish get_change_impact's optional params as actually optional (TRA-962) ([#979](https://github.com/nikolai-vysotskyi/trace-mcp/issues/979))


### Performance

* **app:** measure and fix time to first useful paint, per screen ([#955](https://github.com/nikolai-vysotskyi/trace-mcp/issues/955))
* **indexer:** make a reindex that finds nothing cost nothing (TRA-935) ([#964](https://github.com/nikolai-vysotskyi/trace-mcp/issues/964))
* **indexer:** stop probing every manifest name with its own syscall ([#950](https://github.com/nikolai-vysotskyi/trace-mcp/issues/950))
* **savings:** close the response-token measurement tail and stop crediting mutations (TRA-945) ([#965](https://github.com/nikolai-vysotskyi/trace-mcp/issues/965))
* **session:** measure the per-session baseline instead of guessing at it (TRA-925) ([#962](https://github.com/nikolai-vysotskyi/trace-mcp/issues/962))
* **tools:** stop three tools answering more than they were asked (TRA-952) ([#969](https://github.com/nikolai-vysotskyi/trace-mcp/issues/969))


### Documentation

* **antipatterns:** record TRA-944 decision — leave detectMemoryLeak's LIKE group unindexed ([#960](https://github.com/nikolai-vysotskyi/trace-mcp/issues/960))
* **comparisons:** read the largest table entry at source for the first time ([#945](https://github.com/nikolai-vysotskyi/trace-mcp/issues/945))
* **comparisons:** the session-memory entry does not index code — it delegates ([#948](https://github.com/nikolai-vysotskyi/trace-mcp/issues/948))
* make the home page eligible for the code graph mcp cluster ([#966](https://github.com/nikolai-vysotskyi/trace-mcp/issues/966))
* recapture the app screenshots so the dark frame stops photographing the harness (TRA-958) ([#978](https://github.com/nikolai-vysotskyi/trace-mcp/issues/978))
* refresh the app screenshots and correct a stale checklist claim (TRA-955) ([#970](https://github.com/nikolai-vysotskyi/trace-mcp/issues/970))


### Tests

* **design-tokens:** cover parseColor edge cases directly ([#971](https://github.com/nikolai-vysotskyi/trace-mcp/issues/971))
* **launcher:** give the node-probe tests a budget that clears CI contention ([#973](https://github.com/nikolai-vysotskyi/trace-mcp/issues/973))
* **manifests:** anchor the PR-benchmark exemption to the claim, not its neighbourhood (TRA-883) ([#914](https://github.com/nikolai-vysotskyi/trace-mcp/issues/914))

## [3.18.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.17.1...v3.18.0) (2026-09-05)


### Features

* **analytics:** apply and roll back startup-context recommendations (TRA-769) ([#869](https://github.com/nikolai-vysotskyi/trace-mcp/issues/869))
* **analytics:** watch the startup block for growth and notify with one number (TRA-865) ([#907](https://github.com/nikolai-vysotskyi/trace-mcp/issues/907))
* **app:** vector masters and a build script for the app icon (TRA-780) ([#925](https://github.com/nikolai-vysotskyi/trace-mcp/issues/925))
* **docs:** the README download buttons fill the column on a phone (TRA-863) ([#901](https://github.com/nikolai-vysotskyi/trace-mcp/issues/901))
* **indexer:** resolve Ruby require/require_relative import edges (TRA-900) ([#934](https://github.com/nikolai-vysotskyi/trace-mcp/issues/934))
* **state:** register the SKILL.state protocol as an MCP prompt (TRA-799) ([#859](https://github.com/nikolai-vysotskyi/trace-mcp/issues/859))
* **tools:** per-call compute ceiling for heavy graph traversals ([#894](https://github.com/nikolai-vysotskyi/trace-mcp/issues/894))


### Bug Fixes

* **ai:** stop retrying a dead embedding endpoint forever, and stop logging a total failure as "completed" (TRA-812) ([#906](https://github.com/nikolai-vysotskyi/trace-mcp/issues/906))
* **analytics:** gate active_users.month while the window is still filling, and give the savings tripwire a receiver (TRA-843) ([#891](https://github.com/nikolai-vysotskyi/trace-mcp/issues/891))
* **ci:** only a claimed issue collides in check-duplicate-pr (TRA-856) ([#897](https://github.com/nikolai-vysotskyi/trace-mcp/issues/897))
* **daemon:** attribute SIGTERM shutdowns with process-side exit context (TRA-809) ([#871](https://github.com/nikolai-vysotskyi/trace-mcp/issues/871))
* **daemon:** never index or watch a dangerous project root (TRA-893) ([#923](https://github.com/nikolai-vysotskyi/trace-mcp/issues/923))
* **daemon:** record who asks for every daemon stop (TRA-850) ([#893](https://github.com/nikolai-vysotskyi/trace-mcp/issues/893))
* **daemon:** stop the file watcher before awaiting the initial index on shutdown ([#881](https://github.com/nikolai-vysotskyi/trace-mcp/issues/881))
* **docs:** dark-appearance app screenshots for the landing gallery (TRA-851) ([#898](https://github.com/nikolai-vysotskyi/trace-mcp/issues/898))
* **guard:** move server↔hook sentinels out of $TMPDIR (TRA-869) ([#908](https://github.com/nikolai-vysotskyi/trace-mcp/issues/908))
* **indexer:** resolve C/C++ imports, the next language after Rust (TRA-832) ([#895](https://github.com/nikolai-vysotskyi/trace-mcp/issues/895))
* **launcher:** pick the newest package backup, not the first one listed (TRA-881) ([#916](https://github.com/nikolai-vysotskyi/trace-mcp/issues/916))
* **launcher:** stop a throwaway TRACE_MCP_HOME from breaking the real MCP launcher path ([#937](https://github.com/nikolai-vysotskyi/trace-mcp/issues/937))
* **mirror:** exempt spill reads, make the rewrite byte-deterministic (TRA-860) ([#903](https://github.com/nikolai-vysotskyi/trace-mcp/issues/903))
* **scripts:** stop verify-upgrade-path.mjs from bouncing the real daemon (TRA-890) ([#921](https://github.com/nikolai-vysotskyi/trace-mcp/issues/921))
* **tools:** report dropped fs events in get_index_health (TRA-813) ([#875](https://github.com/nikolai-vysotskyi/trace-mcp/issues/875))
* **watcher:** stop() must wait for a handler that already started (TRA-808) ([#866](https://github.com/nikolai-vysotskyi/trace-mcp/issues/866))


### Performance

* **app:** stop freezing the whole app for the length of a daemon restart (TRA-806) ([#867](https://github.com/nikolai-vysotskyi/trace-mcp/issues/867))
* **app:** time the synchronous half of every UI action, and record the 3.17.0 baseline (TRA-835) ([#904](https://github.com/nikolai-vysotskyi/trace-mcp/issues/904))
* **daemon:** release idle extract workers instead of holding ~420 MB forever (TRA-811) ([#874](https://github.com/nikolai-vysotskyi/trace-mcp/issues/874))
* **savings:** score token savings against the measured response, not a constant (TRA-880) ([#915](https://github.com/nikolai-vysotskyi/trace-mcp/issues/915))


### Documentation

* **comparisons:** profile the largest unread peer, take its measurement discipline ([#940](https://github.com/nikolai-vysotskyi/trace-mcp/issues/940))
* **comparisons:** profile the last unread large peer at source, file the two mechanisms worth taking ([#880](https://github.com/nikolai-vysotskyi/trace-mcp/issues/880))
* **comparisons:** record the discipline gap as closed, not open ([#944](https://github.com/nikolai-vysotskyi/trace-mcp/issues/944))
* guard the searchable name after the trace rename (TRA-879) ([#911](https://github.com/nikolai-vysotskyi/trace-mcp/issues/911))
* guard the visible home page copy carries trace-mcp (TRA-907) ([#929](https://github.com/nikolai-vysotskyi/trace-mcp/issues/929))
* **init:** route agents to the SKILL.state tools (TRA-884) ([#913](https://github.com/nikolai-vysotskyi/trace-mcp/issues/913))
* link the six /vs/ pages from the README; record the TRA-905 index-coverage decision ([#931](https://github.com/nikolai-vysotskyi/trace-mcp/issues/931))
* **perf:** preregister and version-stamp every published benchmark (TRA-920) ([#943](https://github.com/nikolai-vysotskyi/trace-mcp/issues/943))
* restate every published savings number on the corrected basis (TRA-904) ([#935](https://github.com/nikolai-vysotskyi/trace-mcp/issues/935))
* **roadmap:** revision 2026-09-05 — the savings counter was an identity, presets move 3.5% of the block (TRA-898) ([#927](https://github.com/nikolai-vysotskyi/trace-mcp/issues/927))
* **seo:** retarget the telemetry page at the 'mcp tracing' query (TRA-897) ([#926](https://github.com/nikolai-vysotskyi/trace-mcp/issues/926))
* **seo:** stop conceding a benchmark we now have on three /vs/ pages (TRA-876) ([#910](https://github.com/nikolai-vysotskyi/trace-mcp/issues/910))
* **site:** add Team section ([#920](https://github.com/nikolai-vysotskyi/trace-mcp/issues/920))


### Tests

* **indexer:** stop the crash-loop dedup case from depending on any timer (TRA-885) ([#918](https://github.com/nikolai-vysotskyi/trace-mcp/issues/918))
* **indexer:** stop the crash-loop dedup case from running the idle timer ([#912](https://github.com/nikolai-vysotskyi/trace-mcp/issues/912))
* measure the mechanical share of real agent edits (TRA-862 gate — fails) ([#905](https://github.com/nikolai-vysotskyi/trace-mcp/issues/905))
* **tools:** enforce cross-tool routing hints with a family drift gate (TRA-842) ([#888](https://github.com/nikolai-vysotskyi/trace-mcp/issues/888))


### Chores

* **security:** deny-by-default token permissions in ga4-snapshot + scanner-config ledger (TRA-903) ([#928](https://github.com/nikolai-vysotskyi/trace-mcp/issues/928))


### CI/CD

* **release:** attach provenance bundles and an SPDX SBOM to releases (TRA-902) ([#932](https://github.com/nikolai-vysotskyi/trace-mcp/issues/932))

## [3.17.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.17.0...v3.17.1) (2026-09-04)


### Bug Fixes

* **daemon:** stop reporting requested shutdowns as exit=1 (TRA-849) ([#890](https://github.com/nikolai-vysotskyi/trace-mcp/issues/890))
* **docs:** a narrow banner cut so the README header stays readable on a phone (TRA-827) ([#877](https://github.com/nikolai-vysotskyi/trace-mcp/issues/877))
* **hooks:** let Bash fall back when trace-mcp is unreachable (TRA-845) ([#889](https://github.com/nikolai-vysotskyi/trace-mcp/issues/889))
* **launcher:** refuse to heal launcher.env when the path is not a regular file ([#883](https://github.com/nikolai-vysotskyi/trace-mcp/issues/883))
* **release:** import the Developer ID certificate ourselves (TRA-844) ([#887](https://github.com/nikolai-vysotskyi/trace-mcp/issues/887))
* **state:** bound the global state.db instead of growing it forever (TRA-830) ([#879](https://github.com/nikolai-vysotskyi/trace-mcp/issues/879))
* **watcher:** reconcile the index when the OS drops fs events ([#892](https://github.com/nikolai-vysotskyi/trace-mcp/issues/892))


### Documentation

* regenerate the config index after db.path lost its default (TRA-810) ([#870](https://github.com/nikolai-vysotskyi/trace-mcp/issues/870))

## [3.17.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.16.0...v3.17.0) (2026-09-04)


### Features

* **analytics:** startup-context audit — what every session pays for before the first message ([#843](https://github.com/nikolai-vysotskyi/trace-mcp/issues/843))
* **analytics:** startup-text compressor — drop what the block already says (TRA-770) ([#845](https://github.com/nikolai-vysotskyi/trace-mcp/issues/845))
* **app:** split app and daemon updates into independent checks ([#790](https://github.com/nikolai-vysotskyi/trace-mcp/issues/790))
* **distribution:** publish the site URL to the MCP registry and npm (TRA-792) ([#855](https://github.com/nikolai-vysotskyi/trace-mcp/issues/855))
* **mirror:** default the Read/Bash window to 24/12, add an opt-in char cap (TRA-750) ([#832](https://github.com/nikolai-vysotskyi/trace-mcp/issues/832))
* **site:** red means danger, not brand — monochrome CTA and chrome (TRA-739) ([#840](https://github.com/nikolai-vysotskyi/trace-mcp/issues/840))


### Bug Fixes

* **app:** a number stops breaking in half, and a Korean word stops splitting (TRA-803) ([#865](https://github.com/nikolai-vysotskyi/trace-mcp/issues/865))
* **app:** clamp the sheet to the window so the first-run actions stay reachable (TRA-794) ([#856](https://github.com/nikolai-vysotskyi/trace-mcp/issues/856))
* **app:** the German KPI label no longer truncates and the wizard uses the app's informal tone (TRA-591) ([#838](https://github.com/nikolai-vysotskyi/trace-mcp/issues/838))
* **docs:** correct the stale tool/resource counts in the README diagram (TRA-608) ([#830](https://github.com/nikolai-vysotskyi/trace-mcp/issues/830))
* **docs:** regenerate config-index after db.path lost its schema default
* **docs:** regenerate llms-full.txt alongside the config index
* **docs:** regenerate stale sitemap lastmod ([#858](https://github.com/nikolai-vysotskyi/trace-mcp/issues/858))
* **docs:** stop the sitemap guard failing on merge-date drift (TRA-800) ([#862](https://github.com/nikolai-vysotskyi/trace-mcp/issues/862))
* **hooks:** port the guard v2 navigation gate to Windows (TRA-757) ([#836](https://github.com/nikolai-vysotskyi/trace-mcp/issues/836))
* **launcher:** an unreadable launcher.env must not kill the server (TRA-797) ([#861](https://github.com/nikolai-vysotskyi/trace-mcp/issues/861))
* **launcher:** refuse to start the server on an unsupported node (TRA-755) ([#831](https://github.com/nikolai-vysotskyi/trace-mcp/issues/831))
* **launcher:** resolve node from a prefix only pkg_roots knows (TRA-742) ([#833](https://github.com/nikolai-vysotskyi/trace-mcp/issues/833))
* **server:** report the attached stdio session so the guard stops degrading (TRA-773) ([#846](https://github.com/nikolai-vysotskyi/trace-mcp/issues/846))
* **server:** the client-profile notice was an instruction, not a note (TRA-796) ([#860](https://github.com/nikolai-vysotskyi/trace-mcp/issues/860))
* **state:** sweep orphaned tmp files in state subdirectories (TRA-783) ([#849](https://github.com/nikolai-vysotskyi/trace-mcp/issues/849))
* **tools:** report the real index path in get_index_health (TRA-802) ([#864](https://github.com/nikolai-vysotskyi/trace-mcp/issues/864))
* **web:** left-align comparison table cells kramdown centres (TRA-741) ([#821](https://github.com/nikolai-vysotskyi/trace-mcp/issues/821))


### Documentation

* benchmark_project is an estimator, not measured tool output (TRA-762) ([#837](https://github.com/nikolai-vysotskyi/trace-mcp/issues/837))
* **comparisons:** give CodeGraphContext a real hub summary (TRA-768) ([#847](https://github.com/nikolai-vysotskyi/trace-mcp/issues/847))
* **comparisons:** give each head-to-head peer real coverage on the hub (TRA-767) ([#842](https://github.com/nikolai-vysotskyi/trace-mcp/issues/842))
* generate a complete config index, and fix the preset-default claim (TRA-801) ([#863](https://github.com/nikolai-vysotskyi/trace-mcp/issues/863))
* **seo:** structured data, citable comparison hub, and number-drift guards (TRA-419) ([#841](https://github.com/nikolai-vysotskyi/trace-mcp/issues/841))
* **site:** cobalt accent instead of red, README header as a generated banner ([#839](https://github.com/nikolai-vysotskyi/trace-mcp/issues/839))


### Chores

* **app-deps:** bump fast-uri and @xmldom/xmldom to patched versions ([#852](https://github.com/nikolai-vysotskyi/trace-mcp/issues/852))
* **security:** scope ga4-snapshot permissions to the job, document alert triage ([#818](https://github.com/nikolai-vysotskyi/trace-mcp/issues/818))


### CI/CD

* make the audit gate depend on advisories, not on npm's uptime ([#853](https://github.com/nikolai-vysotskyi/trace-mcp/issues/853))
* unblock the board — audit job timeouts, and the docs lastmod master is red on ([#850](https://github.com/nikolai-vysotskyi/trace-mcp/issues/850))

## [3.16.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.15.0...v3.16.0) (2026-09-03)


### Features

* **analytics:** publish the client-reporting gate in adoption.yml (TRA-748) ([#827](https://github.com/nikolai-vysotskyi/trace-mcp/issues/827))
* **docs:** rebuild the first screen of the site and the README around one download (TRA-738) ([#819](https://github.com/nikolai-vysotskyi/trace-mcp/issues/819))


### Bug Fixes

* **app:** the theme switcher applies without a restart (TRA-754) ([#828](https://github.com/nikolai-vysotskyi/trace-mcp/issues/828))
* **doctor:** stop flagging trace-mcp's own tool names as competitor directives
* **security:** patch fast-uri/qs advisories and enforce the audit invariant in CI (TRA-733) ([#817](https://github.com/nikolai-vysotskyi/trace-mcp/issues/817))


### Documentation

* **roadmap:** calls is a GA4 custom dimension, not a metric ([#826](https://github.com/nikolai-vysotskyi/trace-mcp/issues/826))

## [3.15.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.14.0...v3.15.0) (2026-09-03)


### Features

* **app:** detect a second installed trace-mcp.app bundle (TRA-692) ([#798](https://github.com/nikolai-vysotskyi/trace-mcp/issues/798))
* **app:** surface a second installed app copy in the app menu (TRA-692)
* **app:** WindowTabBar becomes a real tab bar (TRA-700) ([#807](https://github.com/nikolai-vysotskyi/trace-mcp/issues/807))
* **guard:** guard v2 — intervene only where the win is measured (TRA-711) ([#810](https://github.com/nikolai-vysotskyi/trace-mcp/issues/810))
* **hooks:** Read/Bash output mirror prototype (TRA-725, E1') ([#815](https://github.com/nikolai-vysotskyi/trace-mcp/issues/815))
* **plugins:** add Agent Plugins v1.0.0 root manifest and MCP config (TRA-634) ([#791](https://github.com/nikolai-vysotskyi/trace-mcp/issues/791))


### Bug Fixes

* **analytics:** keep session ingestion current and make staleness visible (TRA-695) ([#802](https://github.com/nikolai-vysotskyi/trace-mcp/issues/802))
* collect ~/.trace-mcp state that nothing ever swept (TRA-702) ([#804](https://github.com/nikolai-vysotskyi/trace-mcp/issues/804))
* **daemon:** name the dropped dangerous root instead of re-asking for a hint (TRA-720) ([#814](https://github.com/nikolai-vysotskyi/trace-mcp/issues/814))
* **daemon:** report cleanup-tier failures on project removal (TRA-559) ([#797](https://github.com/nikolai-vysotskyi/trace-mcp/issues/797))
* **hooks:** strip CRLF from mirror hook output on Windows (TRA-743) ([#822](https://github.com/nikolai-vysotskyi/trace-mcp/issues/822))
* **indexer:** stop mangling hyphenated CMake targets and add_subdirectory edges (TRA-622) ([#750](https://github.com/nikolai-vysotskyi/trace-mcp/issues/750))
* **launcher:** resolve cli.js independently of the selected node (TRA-701) ([#806](https://github.com/nikolai-vysotskyi/trace-mcp/issues/806))
* **launcher:** stop the legacy bin path freezing at its install-time shim (TRA-716) ([#809](https://github.com/nikolai-vysotskyi/trace-mcp/issues/809))
* **migration:** copy files byte-for-byte, not through a UTF-8 string (TRA-732) ([#816](https://github.com/nikolai-vysotskyi/trace-mcp/issues/816))
* **navigation:** resolve cwd-relative paths to the indexed file (TRA-693) ([#800](https://github.com/nikolai-vysotskyi/trace-mcp/issues/800))
* **serve:** keep daemon auto-spawn off the stdio handshake path ([#805](https://github.com/nikolai-vysotskyi/trace-mcp/issues/805))
* **serve:** move auto-update off the MCP initialize path (TRA-703) ([#808](https://github.com/nikolai-vysotskyi/trace-mcp/issues/808))
* **web:** sweep the scroll hint, the one label nothing measured (TRA-564) ([#794](https://github.com/nikolai-vysotskyi/trace-mcp/issues/794))


### Performance

* **app:** code-split the four secondary project tabs out of startup (TRA-593) ([#792](https://github.com/nikolai-vysotskyi/trace-mcp/issues/792))
* **hooks:** detach the reindex dispatch so an edit never waits on the daemon ([#801](https://github.com/nikolai-vysotskyi/trace-mcp/issues/801))


### Documentation

* **comparisons:** refresh peer facts and record this pass's source reads ([#777](https://github.com/nikolai-vysotskyi/trace-mcp/issues/777))
* competitor-vs-competitor page — Repomix vs codegraph ([#795](https://github.com/nikolai-vysotskyi/trace-mcp/issues/795))
* **seo:** link source files by GitHub URL instead of paths that 404 on the site ([#793](https://github.com/nikolai-vysotskyi/trace-mcp/issues/793))
* **state:** say that trace_state_* is off the default surface (TRA-723) ([#811](https://github.com/nikolai-vysotskyi/trace-mcp/issues/811))


### Tests

* **presets:** guard every preset's tools/list budget, not just the listed ones (TRA-719) ([#812](https://github.com/nikolai-vysotskyi/trace-mcp/issues/812))


### CI/CD

* verify the Windows update path on a real install ([#775](https://github.com/nikolai-vysotskyi/trace-mcp/issues/775))

## [3.14.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.13.0...v3.14.0) (2026-09-02)


### Features

* **docs:** publish the saved-token counter on the homepage and in the README ([#774](https://github.com/nikolai-vysotskyi/trace-mcp/issues/774))
* **tools:** ship the router preset and make batch-as-door deliberate (TRA-675) ([#785](https://github.com/nikolai-vysotskyi/trace-mcp/issues/785))


### Bug Fixes

* **search:** honor glob wildcards in search's file_pattern filter (TRA-676) ([#784](https://github.com/nikolai-vysotskyi/trace-mcp/issues/784))


### Documentation

* **app:** warn app builds &lt;=3.10.0 they must reinstall (TRA-687) ([#786](https://github.com/nikolai-vysotskyi/trace-mcp/issues/786))
* correct Multica agent mcp_config semantics ([#789](https://github.com/nikolai-vysotskyi/trace-mcp/issues/789))
* lead with the benchmark measured on other people's code (TRA-647) ([#752](https://github.com/nikolai-vysotskyi/trace-mcp/issues/752))

## [3.13.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.12.0...v3.13.0) (2026-09-02)


### Features

* **tools:** explain empty results with a capped, data-derived note (TRA-680) ([#779](https://github.com/nikolai-vysotskyi/trace-mcp/issues/779))


### Bug Fixes

* **site:** generate llms-full.txt, guard llms.txt against page drift (TRA-681) ([#780](https://github.com/nikolai-vysotskyi/trace-mcp/issues/780))


### Performance

* **app:** let the Graph tab go quiet when nobody is watching (TRA-683) ([#783](https://github.com/nikolai-vysotskyi/trace-mcp/issues/783))
* **app:** reconcile both TRA-617 passes, measure the app offscreen, price the idle Graph tab ([#781](https://github.com/nikolai-vysotskyi/trace-mcp/issues/781))


### Documentation

* add TechArticle schema to three pages and guard it in CI ([#776](https://github.com/nikolai-vysotskyi/trace-mcp/issues/776))

## [3.12.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.11.0...v3.12.0) (2026-09-02)


### Features

* **app:** first-run setup wizard with MCP client detection and project guessing (TRA-439) ([#710](https://github.com/nikolai-vysotskyi/trace-mcp/issues/710))
* **app:** flag legacy trace-mcp client entries and offer a one-click Migrate (TRA-614) ([#724](https://github.com/nikolai-vysotskyi/trace-mcp/issues/724))
* **core,cli:** trace bin alias, McpServer identity, config paths, and client auto-migration (TRA-611) ([#730](https://github.com/nikolai-vysotskyi/trace-mcp/issues/730))
* **eval:** measure SKILL.state savings on real sessions, not constants (TRA-600) ([#765](https://github.com/nikolai-vysotskyi/trace-mcp/issues/765))
* **state:** implement SKILL.state linear context engine (TRA-596) ([#715](https://github.com/nikolai-vysotskyi/trace-mcp/issues/715))
* **telemetry:** put a funnel behind active installs (TRA-645) ([#745](https://github.com/nikolai-vysotskyi/trace-mcp/issues/745))
* **telemetry:** read the ping's `calls` to measure use, not just setup (TRA-673) ([#773](https://github.com/nikolai-vysotskyi/trace-mcp/issues/773))
* **telemetry:** report daemon starts and unclean stops in the daily ping (TRA-671) ([#770](https://github.com/nikolai-vysotskyi/trace-mcp/issues/770))
* **telemetry:** report the active preset and advertised tool count, and fix the client-name clobber ([#748](https://github.com/nikolai-vysotskyi/trace-mcp/issues/748))
* **web:** cut the hero to one download and one command (TRA-609) ([#718](https://github.com/nikolai-vysotskyi/trace-mcp/issues/718))


### Bug Fixes

* **analytics,hooks,plugins:** recognize trace as a trace-mcp server key (TRA-641) ([#755](https://github.com/nikolai-vysotskyi/trace-mcp/issues/755))
* **app:** a badge tint is opaque, so its measured contrast is the one it renders ([#731](https://github.com/nikolai-vysotskyi/trace-mcp/issues/731))
* **app:** a file row shows its location whole or not at all (TRA-504) ([#725](https://github.com/nikolai-vysotskyi/trace-mcp/issues/725))
* **app:** enable custom WindowTabBar across all platforms including macOS ([#716](https://github.com/nikolai-vysotskyi/trace-mcp/issues/716))
* **app:** Project Overview states a section failure once, without inventing a cause (TRA-662) ([#762](https://github.com/nikolai-vysotskyi/trace-mcp/issues/762))
* **app:** spawn the CLI through a real executable on Windows (TRA-638) ([#738](https://github.com/nikolai-vysotskyi/trace-mcp/issues/738))
* **app:** the guard card says "not running" once, and says what to do about it (TRA-490) ([#759](https://github.com/nikolai-vysotskyi/trace-mcp/issues/759))
* **ci:** exempt the release PR from the duplicate-work guard ([#736](https://github.com/nikolai-vysotskyi/trace-mcp/issues/736))
* **db:** don't crash reindex on cross-file ORM associations (TRA-663) ([#763](https://github.com/nikolai-vysotskyi/trace-mcp/issues/763))
* **docs:** date sitemap pages by author date, not committer date (TRA-637) ([#729](https://github.com/nikolai-vysotskyi/trace-mcp/issues/729))
* **indexer:** stop mangling multi-target .PHONY lines into one symbol (TRA-618) ([#721](https://github.com/nikolai-vysotskyi/trace-mcp/issues/721))
* **indexer:** stop truncating CMake include/find_package/add_subdirectory paths (TRA-670) ([#772](https://github.com/nikolai-vysotskyi/trace-mcp/issues/772))
* **indexer:** support framework and manifest detection in monorepos ([#705](https://github.com/nikolai-vysotskyi/trace-mcp/issues/705)) ([#711](https://github.com/nikolai-vysotskyi/trace-mcp/issues/711))
* **init:** migrate legacy mcp__trace-mcp__ tool prefix in settings.json (TRA-650) ([#756](https://github.com/nikolai-vysotskyi/trace-mcp/issues/756))
* **release:** sign, notarize and staple the macOS DMG container ([#728](https://github.com/nikolai-vysotskyi/trace-mcp/issues/728))
* **scripts:** resolve the CLI state dir instead of hardcoding ~/.trace-mcp (TRA-667) ([#767](https://github.com/nikolai-vysotskyi/trace-mcp/issues/767))
* **server:** fall back to the default preset, not the full surface, on an unknown preset name (TRA-648) ([#753](https://github.com/nikolai-vysotskyi/trace-mcp/issues/753))
* **tests:** use file:// URLs for the trace-home subprocess harness (TRA-672) ([#769](https://github.com/nikolai-vysotskyi/trace-mcp/issues/769))
* **update:** align Windows NSIS naming, fail-closed channel manifest audit, per-bundle running detection (TRA-592) ([#742](https://github.com/nikolai-vysotskyi/trace-mcp/issues/742))
* **web:** drive the homepage footer from docs_nav, and guard it (TRA-629) ([#733](https://github.com/nikolai-vysotskyi/trace-mcp/issues/733))
* **web:** make the landing footer's doc list read down, and pull /Contact up ([#739](https://github.com/nikolai-vysotskyi/trace-mcp/issues/739))
* **web:** raise --text-disabled and dark --accent to clear 4.5:1 (TRA-539) ([#719](https://github.com/nikolai-vysotskyi/trace-mcp/issues/719))
* **web:** stack the hero's two mono caps rows on a phone (TRA-607) ([#771](https://github.com/nikolai-vysotskyi/trace-mcp/issues/771))


### Performance

* **app:** stop staging 132 MB the embedded daemon cannot reach (TRA-605) ([#743](https://github.com/nikolai-vysotskyi/trace-mcp/issues/743))
* **bench:** measure trace-mcp → trace token savings across 4 tokenizers (TRA-613) ([#720](https://github.com/nikolai-vysotskyi/trace-mcp/issues/720))
* **tools:** land role-based tool presets with re-measured budgets (TRA-603, TRA-601) ([#732](https://github.com/nikolai-vysotskyi/trace-mcp/issues/732))


### Documentation

* **config:** document Multica workspace agent MCP preset wiring (TRA-604) ([#747](https://github.com/nikolai-vysotskyi/trace-mcp/issues/747))
* **configuration:** warn that --preset needs a release that has it (TRA-664) ([#764](https://github.com/nikolai-vysotskyi/trace-mcp/issues/764))
* **contributing:** record why master's protection is not strict ([#751](https://github.com/nikolai-vysotskyi/trace-mcp/issues/751))
* decide the trace rename — command, not project (TRA-644) ([#741](https://github.com/nikolai-vysotskyi/trace-mcp/issues/741))
* link the docs pages into four topical clusters ([#757](https://github.com/nikolai-vysotskyi/trace-mcp/issues/757))
* point the state-directory and CLI references at what the code actually does (TRA-666) ([#766](https://github.com/nikolai-vysotskyi/trace-mcp/issues/766))
* read the PR-benchmark counts from the data file, not by hand ([#760](https://github.com/nikolai-vysotskyi/trace-mcp/issues/760))
* refresh app screenshots at v3.11.0 (TRA-630) ([#746](https://github.com/nikolai-vysotskyi/trace-mcp/issues/746))
* **roadmap:** activation measures setup, not use — read `calls` by client (TRA-668) ([#768](https://github.com/nikolai-vysotskyi/trace-mcp/issues/768))
* **roadmap:** add the evidence item — the one outside measurement is on no entry surface (TRA-616) ([#749](https://github.com/nikolai-vysotskyi/trace-mcp/issues/749))
* **roadmap:** record the State Engine positioning question (TRA-616) ([#754](https://github.com/nikolai-vysotskyi/trace-mcp/issues/754))
* **roadmap:** revise for v3.11.0 — presets supersede tool consolidation, adoption is live (TRA-625) ([#740](https://github.com/nikolai-vysotskyi/trace-mcp/issues/740))


### Tests

* **app:** give the AskTab lazy-import test a timeout that fits what it loads ([#734](https://github.com/nikolai-vysotskyi/trace-mcp/issues/734))
* **app:** wait for the guessed-project card before clicking Change folder (TRA-640) ([#761](https://github.com/nikolai-vysotskyi/trace-mcp/issues/761))


### CI/CD

* fail when waiting_for_release is set against an unmerged PR (TRA-659) ([#758](https://github.com/nikolai-vysotskyi/trace-mcp/issues/758))
* **release:** gate the Apple signing secrets behind a branch-protected environment ([#737](https://github.com/nikolai-vysotskyi/trace-mcp/issues/737))

## [3.11.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.10.0...v3.11.0) (2026-09-01)


### Features

* **topology,memory:** add stale root pruning to topology.db and decisions.db (TRA-595) ([#714](https://github.com/nikolai-vysotskyi/trace-mcp/issues/714))


### Bug Fixes

* **app:** clamp KpiTile label and comparison spans to preserve TILE_H (TRA-492) ([#713](https://github.com/nikolai-vysotskyi/trace-mcp/issues/713))
* **app:** remove broken native macOS tab bar under hiddenInset (TRA-587) ([#708](https://github.com/nikolai-vysotskyi/trace-mcp/issues/708))
* **app:** resolve autoUpdater dynamic export and wrap long menu header status text ([#707](https://github.com/nikolai-vysotskyi/trace-mcp/issues/707))
* **init:** update tool routing table and stale hint references (TRA-579) ([#712](https://github.com/nikolai-vysotskyi/trace-mcp/issues/712))

## [3.10.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.9.0...v3.10.0) (2026-08-31)


### Features

* **app:** the app installs and repairs its own daemon (TRA-438) ([#692](https://github.com/nikolai-vysotskyi/trace-mcp/issues/692))
* **bench:** measure PR-review context cost on 60 real merged PRs (TRA-534) ([#699](https://github.com/nikolai-vysotskyi/trace-mcp/issues/699))
* **docs:** lead with the signed DMG on the site and in the README ([#697](https://github.com/nikolai-vysotskyi/trace-mcp/issues/697))


### Bug Fixes

* **ci:** stop compiling better-sqlite3 — use its bundled prebuilds (TRA-567) ([#700](https://github.com/nikolai-vysotskyi/trace-mcp/issues/700))
* **config:** rewrite the pre-v3.3 `tools.preset: "full"` default on upgrade (TRA-538) ([#693](https://github.com/nikolai-vysotskyi/trace-mcp/issues/693))
* **indexer:** resolve Rust imports, the next language after Java (TRA-565) ([#698](https://github.com/nikolai-vysotskyi/trace-mcp/issues/698))
* **release:** demote an unverified release out of `latest` (TRA-566) ([#701](https://github.com/nikolai-vysotskyi/trace-mcp/issues/701))
* **site:** light-mode disabled text was measured against the wrong background ([#695](https://github.com/nikolai-vysotskyi/trace-mcp/issues/695))


### Tests

* **update:** verify the upgrade path against real releases (TRA-562) ([#694](https://github.com/nikolai-vysotskyi/trace-mcp/issues/694))

## [3.9.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.8.0...v3.9.0) (2026-08-30)


### Features

* **app:** move macOS to electron-updater and delete the staged-zip updater (TRA-437) ([#689](https://github.com/nikolai-vysotskyi/trace-mcp/issues/689))


### Documentation



### Tests

* **app:** cover the restart-budget guard where checkHealth calls it (TRA-558) ([#688](https://github.com/nikolai-vysotskyi/trace-mcp/issues/688))

## [3.8.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.7.0...v3.8.0) (2026-08-30)


### Features

* **analytics:** price the saved-token counter server-side, capped for inflation ([#682](https://github.com/nikolai-vysotskyi/trace-mcp/issues/682))
* **app:** sign and notarize macOS builds, ship DMG per architecture ([#584](https://github.com/nikolai-vysotskyi/trace-mcp/issues/584))


### Bug Fixes

* **app:** a "starting" daemon must not refill the restart budget (TRA-543) ([#683](https://github.com/nikolai-vysotskyi/trace-mcp/issues/683))
* **daemon:** a losing spawn can no longer report the live daemon as dead (TRA-525) ([#663](https://github.com/nikolai-vysotskyi/trace-mcp/issues/663))
* **update:** re-check whether the app is running per bundle (TRA-555) ([#687](https://github.com/nikolai-vysotskyi/trace-mcp/issues/687))
* **update:** update every installed bundle, not just the resolved one (TRA-535) ([#672](https://github.com/nikolai-vysotskyi/trace-mcp/issues/672))


### Documentation

* **vs:** read Serena's source, correct four rows in its favour (TRA-547) ([#684](https://github.com/nikolai-vysotskyi/trace-mcp/issues/684))

## [3.7.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.6.0...v3.7.0) (2026-08-30)


### Features

* **telemetry:** add client and timezone dimensions to the daily ping ([#659](https://github.com/nikolai-vysotskyi/trace-mcp/issues/659))
* **telemetry:** country, model and indexed-repo count; drop raw timezone ([#667](https://github.com/nikolai-vysotskyi/trace-mcp/issues/667))
* **telemetry:** install type, previous version and machine class ([#671](https://github.com/nikolai-vysotskyi/trace-mcp/issues/671))


### Bug Fixes

* **app:** a project tab must not hold a daemon socket while it is off screen ([#670](https://github.com/nikolai-vysotskyi/trace-mcp/issues/670))
* **app:** delete the 20px segmented control, not its latest victim (TRA-522) ([#658](https://github.com/nikolai-vysotskyi/trace-mcp/issues/658))
* **app:** one focus ring per control, on the control's own boundary (TRA-521) ([#662](https://github.com/nikolai-vysotskyi/trace-mcp/issues/662))
* **app:** stop the daemon restart loop the wedged guard was meant to stop (TRA-543) ([#681](https://github.com/nikolai-vysotskyi/trace-mcp/issues/681))
* **app:** the graph filter popover stays inside the graph pane ([#661](https://github.com/nikolai-vysotskyi/trace-mcp/issues/661))
* **app:** the tab bar is 20px, not 36 — lights back on the tab centre line (TRA-523) ([#664](https://github.com/nikolai-vysotskyi/trace-mcp/issues/664))
* **ci:** publish the adoption snapshot to a data branch, not a PR ([#678](https://github.com/nikolai-vysotskyi/trace-mcp/issues/678))
* **ci:** route the adoption snapshot through a PR, not a push to master ([#674](https://github.com/nikolai-vysotskyi/trace-mcp/issues/674))
* **daemon:** decision rows survived project removal in every build (TRA-542) ([#680](https://github.com/nikolai-vysotskyi/trace-mcp/issues/680))
* **docs:** the sitemap generator stops revising published dates backwards ([#652](https://github.com/nikolai-vysotskyi/trace-mcp/issues/652))
* **registry:** stop agent workdirs leaking into the registry and topology store (TRA-527) ([#660](https://github.com/nikolai-vysotskyi/trace-mcp/issues/660))
* restore what [#659](https://github.com/nikolai-vysotskyi/trace-mcp/issues/659) reverted, gate the shape that let it through (TRA-528) ([#665](https://github.com/nikolai-vysotskyi/trace-mcp/issues/665))
* **svelte:** extract $props() destructuring as component props ([#668](https://github.com/nikolai-vysotskyi/trace-mcp/issues/668))
* **web:** label, focus and keyboard-reach the landing quickstart terminal ([#676](https://github.com/nikolai-vysotskyi/trace-mcp/issues/676))


### Performance

* **app:** load the Ask tab's markdown stack with the tab (TRA-532) ([#669](https://github.com/nikolai-vysotskyi/trace-mcp/issues/669))


### Documentation



### CI/CD

* **codeql:** exclude the filesystem-taint rule family (TRA-518) ([#653](https://github.com/nikolai-vysotskyi/trace-mcp/issues/653))
* lockfile, Dependabot and CI coverage for packages/vscode-extension ([#654](https://github.com/nikolai-vysotskyi/trace-mcp/issues/654))

## [3.6.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.5.2...v3.6.0) (2026-08-30)


### Features

* **clients:** report each client's current enforcement level (TRA-498) ([#637](https://github.com/nikolai-vysotskyi/trace-mcp/issues/637))
* **server:** tailor the advertised surface to the connected MCP client (TRA-513) ([#648](https://github.com/nikolai-vysotskyi/trace-mcp/issues/648))


### Bug Fixes

* **app:** MCP clients — the row actions never ran, and six drifted rows took six clicks (TRA-497) ([#638](https://github.com/nikolai-vysotskyi/trace-mcp/issues/638))
* **app:** Project Overview reads all three daemon states, not one (TRA-489) ([#632](https://github.com/nikolai-vysotskyi/trace-mcp/issues/632))
* **app:** shorten the Russian KPI delta caption to one line (TRA-464) ([#630](https://github.com/nikolai-vysotskyi/trace-mcp/issues/630))
* **app:** the KPI strip stops arguing with the banner above it (TRA-488) ([#627](https://github.com/nikolai-vysotskyi/trace-mcp/issues/627))
* **app:** the sidebar file row leads with the filename, not the path (TRA-503) ([#640](https://github.com/nikolai-vysotskyi/trace-mcp/issues/640))
* **clients:** a global MCP registration no longer carries the caller's cwd (TRA-501) ([#639](https://github.com/nikolai-vysotskyi/trace-mcp/issues/639))
* **indexer:** resolve Java imports, the next language after Go (TRA-483) ([#623](https://github.com/nikolai-vysotskyi/trace-mcp/issues/623))
* **search:** scope the subproject fan-out to the requested project (TRA-470) ([#626](https://github.com/nikolai-vysotskyi/trace-mcp/issues/626))
* **site:** a code block that scrolls says so, and every scroll region has a ring (TRA-508) ([#645](https://github.com/nikolai-vysotskyi/trace-mcp/issues/645))
* **tools:** get_untested_symbols reports the actionable tier by default (TRA-515) ([#650](https://github.com/nikolai-vysotskyi/trace-mcp/issues/650))
* **update:** target the running bundle, reclaim orphaned staging ([#644](https://github.com/nikolai-vysotskyi/trace-mcp/issues/644))
* **workspace:** a dead daemon gets one verdict from the KPI strip, not two (TRA-495) ([#633](https://github.com/nikolai-vysotskyi/trace-mcp/issues/633))


### Documentation

* add the scip_resolved tier to the stale resolution-tier tables ([#628](https://github.com/nikolai-vysotskyi/trace-mcp/issues/628))
* **comparisons:** profile the largest LSP-native peer, correct its debugger claim (TRA-511) ([#646](https://github.com/nikolai-vysotskyi/trace-mcp/issues/646))
* **design:** a review run must isolate the daemon, not just the screen (TRA-502) ([#641](https://github.com/nikolai-vysotskyi/trace-mcp/issues/641))
* fifth head-to-head page — trace-mcp vs Context Mode ([#629](https://github.com/nikolai-vysotskyi/trace-mcp/issues/629))
* pin /perf/ with a permalink, undoing a soft 404 from [#635](https://github.com/nikolai-vysotskyi/trace-mcp/issues/635) ([#636](https://github.com/nikolai-vysotskyi/trace-mcp/issues/636))
* publish the tool index — 101 registered tools had no entry anywhere (TRA-505) ([#642](https://github.com/nikolai-vysotskyi/trace-mcp/issues/642))
* publish two orphan pages, noindex three internal ones ([#635](https://github.com/nikolai-vysotskyi/trace-mcp/issues/635))


### Tests

* **init:** cover the Hermes guard-hook installer (TRA-514) ([#649](https://github.com/nikolai-vysotskyi/trace-mcp/issues/649))
* skip POSIX exec-bit assertion on Windows in hermes-hooks ([#651](https://github.com/nikolai-vysotskyi/trace-mcp/issues/651))

## [3.5.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.5.1...v3.5.2) (2026-08-30)


### Bug Fixes

* **app:** the dashboard at rest marks nothing selected (TRA-475) ([#617](https://github.com/nikolai-vysotskyi/trace-mcp/issues/617))
* **app:** the sidebar file list can no longer pulse a skeleton forever (TRA-478) ([#622](https://github.com/nikolai-vysotskyi/trace-mcp/issues/622))


### Documentation

* a settled screenshot is not the only frame worth checking (TRA-465) ([#620](https://github.com/nikolai-vysotskyi/trace-mcp/issues/620))


### CI/CD

* fail a PR that duplicates an open PR on the same issue (TRA-476) ([#618](https://github.com/nikolai-vysotskyi/trace-mcp/issues/618))

## [3.5.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.5.0...v3.5.1) (2026-08-30)


### Bug Fixes

* **app:** a baseline taken while the daemon was silent is not a baseline ([#602](https://github.com/nikolai-vysotskyi/trace-mcp/issues/602))
* **app:** centre the daemon-down pane on Project Overview (TRA-469) ([#614](https://github.com/nikolai-vysotskyi/trace-mcp/issues/614))
* **app:** point the quarantine command at the real install path ([#604](https://github.com/nikolai-vysotskyi/trace-mcp/issues/604))
* **app:** Project Overview says a dead daemon once, not six times (TRA-469) ([#611](https://github.com/nikolai-vysotskyi/trace-mcp/issues/611))
* **app:** the KPI strip is a grid of equal tracks, not a wrapping flexbox (TRA-467) ([#608](https://github.com/nikolai-vysotskyi/trace-mcp/issues/608))
* **app:** the projects table shades what its pinned column covers ([#596](https://github.com/nikolai-vysotskyi/trace-mcp/issues/596))
* **app:** the sidebar file list stops blaming the scope for a dead daemon (TRA-471) ([#615](https://github.com/nikolai-vysotskyi/trace-mcp/issues/615))
* **indexer:** reconcile scope on full reindex, keep git-ignored files out ([#610](https://github.com/nikolai-vysotskyi/trace-mcp/issues/610))
* **site:** a scrollable table says so (TRA-461) ([#606](https://github.com/nikolai-vysotskyi/trace-mcp/issues/606))
* **workspace:** measure the pane before the first paint, not after it ([#612](https://github.com/nikolai-vysotskyi/trace-mcp/issues/612))
* **workspace:** two overlapping KPI sets stop wearing the grammar of a partition (TRA-459) ([#605](https://github.com/nikolai-vysotskyi/trace-mcp/issues/605))


### Documentation

* price the default tool surface on one basis everywhere (TRA-448) ([#597](https://github.com/nikolai-vysotskyi/trace-mcp/issues/597))
* re-measure the standard tool surface on comparisons.md (TRA-455) ([#601](https://github.com/nikolai-vysotskyi/trace-mcp/issues/601))
* **workspace:** two comments in Workspace.tsx that TRA-467 left behind ([#616](https://github.com/nikolai-vysotskyi/trace-mcp/issues/616))


### Chores

* **deps:** unblock i18next 26 + react-i18next 17, restore the commander hold ([#607](https://github.com/nikolai-vysotskyi/trace-mcp/issues/607))

## [3.5.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.4.0...v3.5.0) (2026-08-29)


### Features

* **app:** a pop-up language picker with ten languages ([#594](https://github.com/nikolai-vysotskyi/trace-mcp/issues/594))
* **app:** ship Spanish and Simplified Chinese (TRA-389) ([#592](https://github.com/nikolai-vysotskyi/trace-mcp/issues/592))


### Bug Fixes

* **indexer:** resolve Go imports, stop the matrix overclaiming import edges (TRA-449) ([#593](https://github.com/nikolai-vysotskyi/trace-mcp/issues/593))
* **site:** capability marks are monochrome text, not emoji (TRA-447) ([#591](https://github.com/nikolai-vysotskyi/trace-mcp/issues/591))
* **telemetry:** make GA4 count installs as active users, report tokens saved ([#585](https://github.com/nikolai-vysotskyi/trace-mcp/issues/585))
* **update:** trust the bundle's Info.plist over the version marker ([#589](https://github.com/nikolai-vysotskyi/trace-mcp/issues/589))


### Documentation

* bring the i18n docs back in line with what ships (TRA-379) ([#595](https://github.com/nikolai-vysotskyi/trace-mcp/issues/595))


### Tests

* **docs:** guard the default-surface claims on the vs/ comparison pages (TRA-427) ([#586](https://github.com/nikolai-vysotskyi/trace-mcp/issues/586))

## [3.4.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.3.0...v3.4.0) (2026-08-29)


### Features

* **app:** a Language row in the app menu and in Settings (TRA-388) ([#579](https://github.com/nikolai-vysotskyi/trace-mcp/issues/579))


### Bug Fixes

* **app:** never swap a running bundle, never call an already-installed update stuck ([#581](https://github.com/nikolai-vysotskyi/trace-mcp/issues/581))
* **app:** put the sidebar update card on the Lattice layer ([#582](https://github.com/nikolai-vysotskyi/trace-mcp/issues/582))
* **app:** the AppKit tab bar is 28px, not 36 — lights sat 4px low ([#583](https://github.com/nikolai-vysotskyi/trace-mcp/issues/583))


### Documentation

* add the trace-mcp vs codegraph head-to-head page (TRA-427) ([#578](https://github.com/nikolai-vysotskyi/trace-mcp/issues/578))
* dead evidence anchor in skills/README + verified distribution-ledger rows (TRA-393) ([#575](https://github.com/nikolai-vysotskyi/trace-mcp/issues/575))
* disambiguate tune_decision_weights vs tune_weights, record consolidation-retirement policy (TRA-205) ([#577](https://github.com/nikolai-vysotskyi/trace-mcp/issues/577))
* the menu's control column is an inset, not an x coordinate (TRA-388) ([#580](https://github.com/nikolai-vysotskyi/trace-mcp/issues/580))

## [3.3.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.2.0...v3.3.0) (2026-08-29)


### Features

* **app:** i18n runtime, en/ru catalogues and a check against inline strings (TRA-379) ([#535](https://github.com/nikolai-vysotskyi/trace-mcp/issues/535))
* **app:** read Settings, the config schema and the Guard panels from the catalogue (TRA-383) ([#541](https://github.com/nikolai-vysotskyi/trace-mcp/issues/541))
* **app:** read the exploration tabs from the string catalogue (TRA-385) ([#545](https://github.com/nikolai-vysotskyi/trace-mcp/issues/545))
* **app:** read the overview and activity tabs from the catalogue (TRA-384) ([#543](https://github.com/nikolai-vysotskyi/trace-mcp/issues/543))
* **app:** read the workspace, sidebar, app shell and UI primitives from the catalogue (TRA-387) ([#568](https://github.com/nikolai-vysotskyi/trace-mcp/issues/568))
* **app:** translate the application menu, the tray and the main-process dialog (TRA-386) ([#539](https://github.com/nikolai-vysotskyi/trace-mcp/issues/539))
* **server:** progressive tool disclosure — minimal default + load_tools (TRA-402) ([#553](https://github.com/nikolai-vysotskyi/trace-mcp/issues/553)), closes [#519](https://github.com/nikolai-vysotskyi/trace-mcp/issues/519)


### Bug Fixes

* **app:** bound the sidebar material against --surface in both appearances (TRA-369) ([#529](https://github.com/nikolai-vysotskyi/trace-mcp/issues/529))
* **app:** drive the app without taking the screen (TRA-403) ([#554](https://github.com/nikolai-vysotskyi/trace-mcp/issues/554))
* **app:** every unpackaged build runs as an accessory app (TRA-407) ([#559](https://github.com/nikolai-vysotskyi/trace-mcp/issues/559))
* **app:** give Insights' report picker a narrow form so every report stays reachable ([#534](https://github.com/nikolai-vysotskyi/trace-mcp/issues/534))
* **app:** group the app menu by what an item does, and take the theme pill's proportions from the reference (TRA-376) ([#538](https://github.com/nikolai-vysotskyi/trace-mcp/issues/538))
* **app:** guard setActivationPolicy on darwin, give dev:electron the opt-out ([#567](https://github.com/nikolai-vysotskyi/trace-mcp/issues/567))
* **app:** honour TRACE_MCP_AGENT_RUN as well (TRA-403) ([#557](https://github.com/nikolai-vysotskyi/trace-mcp/issues/557))
* **app:** one state for a slow daemon, and numbers that go stale instead of blank ([#550](https://github.com/nikolai-vysotskyi/trace-mcp/issues/550))
* **app:** report a stale npm root only when MCP clients run it ([#537](https://github.com/nikolai-vysotskyi/trace-mcp/issues/537))
* **app:** the native tab bar is a second top band, not a replacement (TRA-399) ([#552](https://github.com/nikolai-vysotskyi/trace-mcp/issues/552))
* **config:** index every registered language by default (TRA-400) ([#549](https://github.com/nikolai-vysotskyi/trace-mcp/issues/549))
* **daemon:** enforce the loaded-project cap in steady state, not just at boot ([#572](https://github.com/nikolai-vysotskyi/trace-mcp/issues/572))
* **daemon:** stop the health watchdog from killing a busy daemon (TRA-421) ([#573](https://github.com/nikolai-vysotskyi/trace-mcp/issues/573))
* **docs:** install surfaces advertised the 99% peak as the token average (TRA-393) ([#542](https://github.com/nikolai-vysotskyi/trace-mcp/issues/542))
* **docs:** name the seven tools retired in v2.0.0, and hint them at call time (TRA-412) ([#566](https://github.com/nikolai-vysotskyi/trace-mcp/issues/566))
* **docs:** photograph the window, and refuse a frame without its chrome (TRA-390) ([#544](https://github.com/nikolai-vysotskyi/trace-mcp/issues/544))
* **indexer:** register the VHDL language plugin, publish a capability matrix ([#547](https://github.com/nikolai-vysotskyi/trace-mcp/issues/547))
* **logger:** serialize Errors logged under the `error` key ([#571](https://github.com/nikolai-vysotskyi/trace-mcp/issues/571))
* **registry:** stop persisting one-shot agent-run checkouts ([#548](https://github.com/nikolai-vysotskyi/trace-mcp/issues/548))
* **site:** give the landing page the accessibility layer the docs already have (TRA-408) ([#561](https://github.com/nikolai-vysotskyi/trace-mcp/issues/561))
* **site:** show one appearance of the app screenshot, not both (TRA-390) ([#546](https://github.com/nikolai-vysotskyi/trace-mcp/issues/546))
* **update:** stop re-downloading the version already installed ([#556](https://github.com/nikolai-vysotskyi/trace-mcp/issues/556))


### Performance

* **app:** stop shipping react-i18next in app.asar, measure startup on the renderer's own clock (TRA-398) ([#551](https://github.com/nikolai-vysotskyi/trace-mcp/issues/551))


### Documentation

* correct stale tool-surface claims and unhardcode homepage counts ([#569](https://github.com/nikolai-vysotskyi/trace-mcp/issues/569))
* correct the sidebar material's backdrop, with the shot matrix (TRA-404) ([#555](https://github.com/nikolai-vysotskyi/trace-mcp/issues/555))
* measure the sidebar material without hijacking the desktop (TRA-404) ([#558](https://github.com/nikolai-vysotskyi/trace-mcp/issues/558))
* reclassify GA4 telemetry credentials as public by design ([#532](https://github.com/nikolai-vysotskyi/trace-mcp/issues/532))
* rewrite the landing page and README framing in a plain voice (TRA-418) ([#574](https://github.com/nikolai-vysotskyi/trace-mcp/issues/574))
* **site:** put the documentation pages in the Nothing design system ([#540](https://github.com/nikolai-vysotskyi/trace-mcp/issues/540))
* stop citing npm downloads — the count is mirror-inflated (TRA-413) ([#564](https://github.com/nikolai-vysotskyi/trace-mcp/issues/564))
* two more surfaces sold a peak token number as the average (TRA-393) ([#562](https://github.com/nikolai-vysotskyi/trace-mcp/issues/562))


### CI/CD

* **codeql:** exclude js/path-injection, encoding the TRA-301 decision (TRA-381) ([#533](https://github.com/nikolai-vysotskyi/trace-mcp/issues/533))
* drop nosemgrep-suppressed findings from the Semgrep SARIF (TRA-411) ([#563](https://github.com/nikolai-vysotskyi/trace-mcp/issues/563))
* fail on invisible Unicode in prose and AI provenance marks ([#565](https://github.com/nikolai-vysotskyi/trace-mcp/issues/565))
* run cross-platform tests on refactoring path changes ([#530](https://github.com/nikolai-vysotskyi/trace-mcp/issues/530))

## [3.2.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.1.1...v3.2.0) (2026-08-29)


### Features

* **app:** bring the Graph Explorer overlay layer onto the design system (TRA-349) ([#505](https://github.com/nikolai-vysotskyi/trace-mcp/issues/505))
* **app:** collapse the sidebar footer into one row that opens an app menu (TRA-363) ([#516](https://github.com/nikolai-vysotskyi/trace-mcp/issues/516))
* **app:** one top band — the surface's toolbar shares the line with the sidebar toggle (TRA-354) ([#518](https://github.com/nikolai-vysotskyi/trace-mcp/issues/518))
* **app:** Theme is one menu row with an inline switcher (TRA-363) ([#522](https://github.com/nikolai-vysotskyi/trace-mcp/issues/522))
* **app:** update Windows through electron-updater instead of the macOS zip path (TRA-360) ([#513](https://github.com/nikolai-vysotskyi/trace-mcp/issues/513))
* **parser:** migrate to the web-tree-sitter 0.26 API (TRA-330) ([#498](https://github.com/nikolai-vysotskyi/trace-mcp/issues/498))


### Bug Fixes

* **api:** return SQLite indexed_at as ISO-8601 UTC ([#520](https://github.com/nikolai-vysotskyi/trace-mcp/issues/520))
* **app:** a glyph names the action — drop sparkles and speech bubbles (TRA-363) ([#525](https://github.com/nikolai-vysotskyi/trace-mcp/issues/525))
* **app:** correct TRA-355's contrast claim and repoint its guard at a live element ([#508](https://github.com/nikolai-vysotskyi/trace-mcp/issues/508))
* **app:** follow the app's Appearance in the native layer, and floor the sidebar material in light (TRA-369) ([#524](https://github.com/nikolai-vysotskyi/trace-mcp/issues/524))
* **app:** put the traffic lights on the top band's centre line (TRA-370) ([#521](https://github.com/nikolai-vysotskyi/trace-mcp/issues/521))
* **app:** report global npm roots the update never touched (TRA-364) ([#515](https://github.com/nikolai-vysotskyi/trace-mcp/issues/515))
* **app:** say the daemon is unreachable instead of "Failed to fetch" (TRA-356) ([#507](https://github.com/nikolai-vysotskyi/trace-mcp/issues/507))
* **app:** stop a locally built .app from hijacking updates, and never call a stuck bundle "up to date" (TRA-357) ([#510](https://github.com/nikolai-vysotskyi/trace-mcp/issues/510))
* **app:** stop the shared toolbar clipping its controls off-window ([#509](https://github.com/nikolai-vysotskyi/trace-mcp/issues/509))
* **daemon:** build each MCP session from a freshly loaded config (TRA-373) ([#526](https://github.com/nikolai-vysotskyi/trace-mcp/issues/526))
* **refactoring:** apply_move now rewrites ESM .js import specifiers (TRA-374) ([#527](https://github.com/nikolai-vysotskyi/trace-mcp/issues/527))
* **refactoring:** normalize path separators before collapsing barrel imports ([#528](https://github.com/nikolai-vysotskyi/trace-mcp/issues/528))
* **tools:** make compact_schemas cover all 141 tools and stop hiding required params (TRA-346) ([#500](https://github.com/nikolai-vysotskyi/trace-mcp/issues/500))


### Documentation

* fix the framework/language counts on the install surfaces (TRA-361) ([#512](https://github.com/nikolai-vysotskyi/trace-mcp/issues/512))
* re-measure the advertised tool surface and correct the comparison (TRA-372) ([#523](https://github.com/nikolai-vysotskyi/trace-mcp/issues/523))
* **readme:** deep-link in-body doc references to trace-mcp.com pages ([#502](https://github.com/nikolai-vysotskyi/trace-mcp/issues/502))
* regenerate every screenshot from one seeded state (TRA-366) ([#517](https://github.com/nikolai-vysotskyi/trace-mcp/issues/517))
* **seo:** per-competitor /vs/ pages, visible dates, token-usage guide (TRA-351) ([#504](https://github.com/nikolai-vysotskyi/trace-mcp/issues/504))


### Tests

* **update:** prove the .app bundle actually moves on npm install (TRA-359) ([#511](https://github.com/nikolai-vysotskyi/trace-mcp/issues/511))


### CI/CD

* publish server.json to the official MCP Registry on release ([#503](https://github.com/nikolai-vysotskyi/trace-mcp/issues/503))
* **release:** do not publish to npm before the app artifacts exist (TRA-362) ([#514](https://github.com/nikolai-vysotskyi/trace-mcp/issues/514))

## [3.1.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.1.0...v3.1.1) (2026-08-29)


### Bug Fixes

* **app:** abort the model-list fetch on unmount ([#493](https://github.com/nikolai-vysotskyi/trace-mcp/issues/493))
* **app:** make quick open readable — paths and ⌘-hints were 1.88:1 (TRA-344) ([#496](https://github.com/nikolai-vysotskyi/trace-mcp/issues/496))
* **guard:** arm the coach grace period at registration, expire it in the hook (TRA-341) ([#492](https://github.com/nikolai-vysotskyi/trace-mcp/issues/492))
* **scan_security:** kill the false positives whose guard sits above the sink ([#497](https://github.com/nikolai-vysotskyi/trace-mcp/issues/497))
* **tools:** actually strip param descriptions at minimal/none verbosity (TRA-345) ([#499](https://github.com/nikolai-vysotskyi/trace-mcp/issues/499))


### Documentation

* move language and framework counts into counts.yml (TRA-275) ([#495](https://github.com/nikolai-vysotskyi/trace-mcp/issues/495))

## [3.1.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v3.0.0...v3.1.0) (2026-08-29)


### Features

* **app:** give the guard a UI on Project Overview (TRA-334) ([#490](https://github.com/nikolai-vysotskyi/trace-mcp/issues/490))


### Bug Fixes

* **security:** drop shells and symlink-following from local spawn/temp paths (TRA-337) ([#489](https://github.com/nikolai-vysotskyi/trace-mcp/issues/489))

## [3.0.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v2.3.0...v3.0.0) (2026-08-29)


### ⚠ BREAKING CHANGES

* Node 20 and 21 are no longer supported; Node >=22 is required.

### Features

* raise the Node floor to 22 and re-ground the dependabot ignores ([#482](https://github.com/nikolai-vysotskyi/trace-mcp/issues/482))


### Bug Fixes

* **app:** close the last hit-target gaps found in the TRA-284 final walk ([#488](https://github.com/nikolai-vysotskyi/trace-mcp/issues/488))
* **daemon:** auto-deregister stale one-shot agent-run workdirs (TRA-335) ([#487](https://github.com/nikolai-vysotskyi/trace-mcp/issues/487))
* **verify:** read embedding_meta as the KV table it actually is ([#485](https://github.com/nikolai-vysotskyi/trace-mcp/issues/485))


### Refactoring

* **app:** retire the legacy palette — one token layer, no ghosts (TRA-315) ([#484](https://github.com/nikolai-vysotskyi/trace-mcp/issues/484))

## [2.3.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v2.2.0...v2.3.0) (2026-08-29)


### Features

* **app:** migrate Notebook to the macOS 26 layer (TRA-310) ([#473](https://github.com/nikolai-vysotskyi/trace-mcp/issues/473))


### Bug Fixes

* **app:** keep the Ask toolbar in the no-provider setup state (TRA-312) ([#475](https://github.com/nikolai-vysotskyi/trace-mcp/issues/475))
* **app:** make the workspace survive the 640x420 minimum window ([#480](https://github.com/nikolai-vysotskyi/trace-mcp/issues/480))
* **registry:** scope index-DB sharing to sequential use (TRA-304) ([#477](https://github.com/nikolai-vysotskyi/trace-mcp/issues/477))
* **registry:** stop the mtime cache serving a stale registry (TRA-326) ([#479](https://github.com/nikolai-vysotskyi/trace-mcp/issues/479))


### Documentation

* **design:** title design PRs with a real Conventional Commits type ([#474](https://github.com/nikolai-vysotskyi/trace-mcp/issues/474))
* require the repo git identity for agent commits so license/cla resolves ([#478](https://github.com/nikolai-vysotskyi/trace-mcp/issues/478))


### Chores

* **ci:** record why each dependabot ignore exists (TRA-328) ([#481](https://github.com/nikolai-vysotskyi/trace-mcp/issues/481))

## [2.2.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v2.1.0...v2.2.0) (2026-08-29)


### Features

* **app:** application menu, keyboard shortcuts and the text-selection fix (TRA-297) ([#471](https://github.com/nikolai-vysotskyi/trace-mcp/issues/471))
* **app:** put the sidebar footer on the row system, add Light/Dark/Auto (TRA-305) ([#464](https://github.com/nikolai-vysotskyi/trace-mcp/issues/464))
* **app:** rebuild Ask on the macOS 26 layer (TRA-312) ([#472](https://github.com/nikolai-vysotskyi/trace-mcp/issues/472))
* **app:** rebuild Graph Explorer chrome and Insights on the macOS 26 layer (TRA-296) ([#468](https://github.com/nikolai-vysotskyi/trace-mcp/issues/468))
* **app:** rebuild MCP clients, Settings and the onboarding sheet (TRA-295) ([#469](https://github.com/nikolai-vysotskyi/trace-mcp/issues/469))
* **app:** rebuild Project Overview on the macOS 26 layer (TRA-293) ([#463](https://github.com/nikolai-vysotskyi/trace-mcp/issues/463))
* **app:** rebuild the workspace dashboard and project table on the macOS 26 layer (TRA-292) ([#461](https://github.com/nikolai-vysotskyi/trace-mcp/issues/461))


### Bug Fixes

* **app:** density pass — sidebar footer height, doubled pane inset, off-grid control padding (TRA-306) ([#467](https://github.com/nikolai-vysotskyi/trace-mcp/issues/467))
* **app:** distinguish a project the daemon forgot from one never indexed ([#465](https://github.com/nikolai-vysotskyi/trace-mcp/issues/465))


### Documentation

* write DESIGN.md, the design system this revision converged on (TRA-307) ([#466](https://github.com/nikolai-vysotskyi/trace-mcp/issues/466))

## [2.1.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v2.0.3...v2.1.0) (2026-08-28)


### Features

* **app:** native vibrancy sidebar + hiddenInset window chrome (TRA-291) ([#453](https://github.com/nikolai-vysotskyi/trace-mcp/issues/453))
* **app:** rewrite the Lattice control primitives on a 20/24/28 capsule scale (TRA-290) ([#456](https://github.com/nikolai-vysotskyi/trace-mcp/issues/456))
* **app:** single macOS 26 token layer, type scale and 4pt geometry ([#458](https://github.com/nikolai-vysotskyi/trace-mcp/issues/458))


### Bug Fixes

* **ci:** give the three full-index jobs real timeout headroom (TRA-298) ([#460](https://github.com/nikolai-vysotskyi/trace-mcp/issues/460))
* **daemon:** require --allow-remote for a non-loopback bind (TRA-301) ([#459](https://github.com/nikolai-vysotskyi/trace-mcp/issues/459))
* **registry:** stable git-remote identity so repeat checkouts reuse one index (TRA-38) ([#450](https://github.com/nikolai-vysotskyi/trace-mcp/issues/450))
* **security:** replace existsSync-then-read/write TOCTOU with safe helpers (TRA-256) ([#452](https://github.com/nikolai-vysotskyi/trace-mcp/issues/452))

## [2.0.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v2.0.2...v2.0.3) (2026-08-28)


### Bug Fixes

* **ci:** restore RELEASE_PLEASE_TOKEN, dropped by the [#438](https://github.com/nikolai-vysotskyi/trace-mcp/issues/438) squash-merge (TRA-171) ([#448](https://github.com/nikolai-vysotskyi/trace-mcp/issues/448))
* **daemon:** ignore dangerous project hints instead of failing MCP startup (TRA-286) ([#449](https://github.com/nikolai-vysotskyi/trace-mcp/issues/449))


### Performance

* **app:** add a fixed workload fixture for the three unmeasured desktop metrics (TRA-258) ([#446](https://github.com/nikolai-vysotskyi/trace-mcp/issues/446))
* **daemon:** cap eager project loading at startup (TRA-278) ([#445](https://github.com/nikolai-vysotskyi/trace-mcp/issues/445))


### Chores

* **telemetry:** make active installs the adoption metric of record ([#438](https://github.com/nikolai-vysotskyi/trace-mcp/issues/438))

## [2.0.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v2.0.1...v2.0.2) (2026-08-28)


### Bug Fixes

* **ci:** use RELEASE_PLEASE_TOKEN so release PR checks fire automatically (TRA-171)
* **docs:** refresh stale sitemap lastmod and run the guard in CI (TRA-282) ([#444](https://github.com/nikolai-vysotskyi/trace-mcp/issues/444))
* **update:** recover an app bundle swap interrupted by a reboot (TRA-280) ([#442](https://github.com/nikolai-vysotskyi/trace-mcp/issues/442))

## [2.0.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v2.0.0...v2.0.1) (2026-08-28)


### Bug Fixes

* **app:** freeze Project and Actions columns in the workspace table (TRA-265) ([#429](https://github.com/nikolai-vysotskyi/trace-mcp/issues/429))
* **daemon:** bound post-update forced reindex attempts (TRA-274) ([#439](https://github.com/nikolai-vysotskyi/trace-mcp/issues/439))
* **docs:** our own surfaces said 85 framework integrations, the registry has 87 (TRA-272) ([#440](https://github.com/nikolai-vysotskyi/trace-mcp/issues/440))
* **docs:** reconcile the README language count and guard every occurrence (TRA-272) ([#437](https://github.com/nikolai-vysotskyi/trace-mcp/issues/437))


### Tests

* **docs:** count MCP tools recursively, not with a top-level glob (TRA-268) ([#433](https://github.com/nikolai-vysotskyi/trace-mcp/issues/433))


### CI/CD

* authenticate release-please with RELEASE_PLEASE_TOKEN (TRA-171) ([#436](https://github.com/nikolai-vysotskyi/trace-mcp/issues/436))

## [2.0.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.51.1...v2.0.0) (2026-08-28)


### ⚠ BREAKING CHANGES

* seven MCP tools are removed. Each was a deprecated alias for a superset tool that already covered it:

| Retired tool (1.x) | Replacement (2.0) |
|---|---|
| `pin_symbol { symbol_id }` | `pin { symbol_id }` |
| `pin_file { file_path }` | `pin { file_path }` |
| `search_with_mode { query, mode }` | `search { query, retriever: mode }` |
| `get_dead_exports { file_pattern }` | `get_dead_code { file_pattern, mode: "exports_only" }` |
| `get_untested_exports { file_pattern }` | `get_untested_symbols { file_pattern, scope: "exports_only" }` |
| `get_session_resume { max_sessions }` | `get_wake_up { scope: "resume", max_sessions }` |
| `get_project_memo { include_history, limit }` | `get_wake_up { scope: "project", include_history, history_limit }` |

Every call is expressible in the replacement without loss of behaviour or response shape. Full notes: [Migrating from 1.x](https://trace-mcp.com/tools-reference.html).

Two rarely-used `search` parameters were also removed: `fusion_weights` (per-channel weights now come from `~/.trace-mcp/tuning.jsonc`, written by `tune_weights`) and `fusion_debug`.

### Features

* retire the 7 deprecated consolidation aliases, cut the search schema (TRA-240) ([#415](https://github.com/nikolai-vysotskyi/trace-mcp/issues/415))


### Bug Fixes

* **app:** don't render a failed metrics fetch as real zeros (TRA-264) ([#428](https://github.com/nikolai-vysotskyi/trace-mcp/issues/428))
* **app:** make Compact denser, sort it like Table, keep the leading / in paths ([#430](https://github.com/nikolai-vysotskyi/trace-mcp/issues/430))
* **app:** make the guard onboarding dialog dismissable and quiet on first launch ([#423](https://github.com/nikolai-vysotskyi/trace-mcp/issues/423))
* **daemon:** honour the tool preset on the daemon-backed path (TRA-250) ([#422](https://github.com/nikolai-vysotskyi/trace-mcp/issues/422))
* **daemon:** record why a silent exit happened (TRA-267) ([#432](https://github.com/nikolai-vysotskyi/trace-mcp/issues/432))
* **docs:** emit og:image on every docs page ([#418](https://github.com/nikolai-vysotskyi/trace-mcp/issues/418))
* **docs:** link every doc page from the shared footer nav ([#419](https://github.com/nikolai-vysotskyi/trace-mcp/issues/419))
* **docs:** refresh sitemap lastmod from git, link docs from README and homepage body ([#426](https://github.com/nikolai-vysotskyi/trace-mcp/issues/426))


### Performance

* **app:** stop shipping node_modules in the artifact, add a perf baseline harness (TRA-257) ([#425](https://github.com/nikolai-vysotskyi/trace-mcp/issues/425))


### Documentation

* **comparisons:** deep-dive pass on the two largest peers + measured tool-surface cost ([#416](https://github.com/nikolai-vysotskyi/trace-mcp/issues/416))
* fix stale language/framework/tool counts in CLAUDE.md and skills (TRA-243) ([#420](https://github.com/nikolai-vysotskyi/trace-mcp/issues/420))
* fix the MCP registry manifest and preset sizes, guard both (TRA-259) ([#427](https://github.com/nikolai-vysotskyi/trace-mcp/issues/427))
* single source of truth for the MCP tool count (TRA-263) ([#431](https://github.com/nikolai-vysotskyi/trace-mcp/issues/431))


### Tests

* **cli:** cover openInBrowser's platform branches and error-swallow (TRA-247) ([#417](https://github.com/nikolai-vysotskyi/trace-mcp/issues/417))


### CI/CD

* **security:** scope CodeQL/Semgrep to shipped code and make Semgrep a real gate ([#424](https://github.com/nikolai-vysotskyi/trace-mcp/issues/424))

## [1.51.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.51.0...v1.51.1) (2026-08-28)


### Bug Fixes

* **guard:** add Windows system directories to the dangerous-root guard (TRA-236) ([#411](https://github.com/nikolai-vysotskyi/trace-mcp/issues/411))
* **hooks:** cut clock spawns in reindex hook, make stats-write flake diagnosable ([#412](https://github.com/nikolai-vysotskyi/trace-mcp/issues/412))


### Performance

* **tools:** stop paying full prose for deprecated consolidation aliases, guard schema size (TRA-239) ([#414](https://github.com/nikolai-vysotskyi/trace-mcp/issues/414))

## [1.51.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.50.0...v1.51.0) (2026-08-28)


### Features

* **plugins:** add click and marshmallow Python framework plugins ([#409](https://github.com/nikolai-vysotskyi/trace-mcp/issues/409))


### Bug Fixes

* **app:** don't render KPI zeros before metrics load; use color tokens ([#400](https://github.com/nikolai-vysotskyi/trace-mcp/issues/400))
* **app:** normalize daemon project_status progress payload ([#401](https://github.com/nikolai-vysotskyi/trace-mcp/issues/401))
* **indexer:** converge coverage after major on-disk change (TRA-231) ([#406](https://github.com/nikolai-vysotskyi/trace-mcp/issues/406))
* **mcp:** strip redundant $schema keyword from tools/list responses ([#398](https://github.com/nikolai-vysotskyi/trace-mcp/issues/398))
* **topology:** route subproject registration through the dangerous-root guard (TRA-232) ([#405](https://github.com/nikolai-vysotskyi/trace-mcp/issues/405))


### Documentation

* **tools:** cross-link overlapping impact and risk tools ([#408](https://github.com/nikolai-vysotskyi/trace-mcp/issues/408))


### Tests

* **tools:** extend schema-budget guard to conditionally-registered tools ([#407](https://github.com/nikolai-vysotskyi/trace-mcp/issues/407))
* **topology:** gate POSIX-only dangerous-root fixtures off Windows ([#410](https://github.com/nikolai-vysotskyi/trace-mcp/issues/410))


### Chores

* **deps:** document commander v15 ignore in dependabot.yml ([#402](https://github.com/nikolai-vysotskyi/trace-mcp/issues/402))

## [1.50.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.49.0...v1.50.0) (2026-08-27)


### Features

* **get_wake_up:** add scope param to unify with get_session_resume / get_project_memo (TRA-206) ([#395](https://github.com/nikolai-vysotskyi/trace-mcp/issues/395))


### Bug Fixes

* **install-app:** verify SHA-256 before extracting or executing release assets (TRA-219) ([#397](https://github.com/nikolai-vysotskyi/trace-mcp/issues/397))

## [1.49.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.48.5...v1.49.0) (2026-08-27)


### Features

* **check_edit_safe:** add depth param to unify with assess_change_risk / get_change_impact (TRA-197) ([#392](https://github.com/nikolai-vysotskyi/trace-mcp/issues/392))
* **get_dead_code:** add exports_only mode, alias get_dead_exports (TRA-199) ([#393](https://github.com/nikolai-vysotskyi/trace-mcp/issues/393))
* **get_untested_symbols:** add scope param, alias get_untested_exports (TRA-203) ([#394](https://github.com/nikolai-vysotskyi/trace-mcp/issues/394))
* **pins:** add unified pin tool, alias pin_file/pin_symbol (TRA-196) ([#391](https://github.com/nikolai-vysotskyi/trace-mcp/issues/391))
* **search:** add retriever param to unify with search_with_mode (TRA-200) ([#388](https://github.com/nikolai-vysotskyi/trace-mcp/issues/388))

## [1.48.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.48.4...v1.48.5) (2026-08-27)


### Bug Fixes

* point app auto-update at trace-mcp releases, not deleted trace-mcp-app-dist ([#386](https://github.com/nikolai-vysotskyi/trace-mcp/issues/386))


### Documentation

* fix remaining stale comments about the deleted app-dist repo ([#387](https://github.com/nikolai-vysotskyi/trace-mcp/issues/387))
* update roadmap — TRA-186 shipped, tool-consolidation scoping is next ([#384](https://github.com/nikolai-vysotskyi/trace-mcp/issues/384))

## [1.48.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.48.3...v1.48.4) (2026-08-27)


### Performance

* **mcp:** trim per-param describe() text, add param-description budget guard (TRA-186) ([#380](https://github.com/nikolai-vysotskyi/trace-mcp/issues/380))

## [1.48.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.48.2...v1.48.3) (2026-08-27)


### Performance

* **mcp:** trim heaviest tool descriptions to cut schema-load token tax (TRA-186) ([#377](https://github.com/nikolai-vysotskyi/trace-mcp/issues/377))

## [1.48.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.48.1...v1.48.2) (2026-08-27)


### Bug Fixes

* **app:** apply staged update on any quit, not just explicit Restart ([#376](https://github.com/nikolai-vysotskyi/trace-mcp/issues/376))
* **daemon:** re-check npm registry periodically, not just at startup ([#372](https://github.com/nikolai-vysotskyi/trace-mcp/issues/372))
* deep-glob fallback masked by unrelated global include pattern (TRA-184) ([#374](https://github.com/nikolai-vysotskyi/trace-mcp/issues/374))
* **registry:** reject /private/tmp as a project root (TRA-185) ([#373](https://github.com/nikolai-vysotskyi/trace-mcp/issues/373))


### Documentation

* refresh product roadmap — 2 items shipped, add tool-schema tax (TRA-188) ([#375](https://github.com/nikolai-vysotskyi/trace-mcp/issues/375))


### CI/CD

* switch release-PR auto-approve to a schedule trigger (TRA-171) ([#370](https://github.com/nikolai-vysotskyi/trace-mcp/issues/370))

## [1.48.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.48.0...v1.48.1) (2026-08-27)


### Bug Fixes

* unify language/framework/tool counts across marketing docs ([#369](https://github.com/nikolai-vysotskyi/trace-mcp/issues/369))


### Documentation

* fix duplicate H1, untargeted titles, unscoped tables, dead-end internal links (TRA-173) ([#368](https://github.com/nikolai-vysotskyi/trace-mcp/issues/368))
* **site:** close AI-search (GEO) gaps — FAQPage schema, TechArticle dates, llms-full.txt (TRA-175) ([#367](https://github.com/nikolai-vysotskyi/trace-mcp/issues/367))


### CI/CD

* auto-approve release-please PR workflow runs (TRA-171) ([#365](https://github.com/nikolai-vysotskyi/trace-mcp/issues/365))

## [1.48.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.47.1...v1.48.0) (2026-08-27)


### Features

* add detail_level to get_feature_context / get_task_context (GH [#334](https://github.com/nikolai-vysotskyi/trace-mcp/issues/334)) ([#353](https://github.com/nikolai-vysotskyi/trace-mcp/issues/353))
* **ci:** SARIF upload for quality gates + security scan (TRA-127) ([#349](https://github.com/nikolai-vysotskyi/trace-mcp/issues/349))
* **config:** add tools.default_detail_level global verbosity default (TRA-168) ([#364](https://github.com/nikolai-vysotskyi/trace-mcp/issues/364))
* **mcp:** add list_projects + call_project_tool cross-project relay (TRA-93) ([#357](https://github.com/nikolai-vysotskyi/trace-mcp/issues/357))


### Bug Fixes

* **app:** migrate status dots to Lattice tokens, delete duplicate StatusDot ([#352](https://github.com/nikolai-vysotskyi/trace-mcp/issues/352))
* **app:** replace emoji glyphs + hardcoded colors with Lattice Icon/Badge ([#351](https://github.com/nikolai-vysotskyi/trace-mcp/issues/351))
* **doctor:** don't silently drop coverage when --fix removes overlap containers ([#338](https://github.com/nikolai-vysotskyi/trace-mcp/issues/338))
* **hooks:** catch recursive/pathless grep-cat in trace-mcp-guard ([#361](https://github.com/nikolai-vysotskyi/trace-mcp/issues/361))
* **init:** stop writing alwaysLoad:true, flag it as stale instead (TRA-142) ([#355](https://github.com/nikolai-vysotskyi/trace-mcp/issues/355))
* **release:** enforce Conventional Commit PR titles (TRA-104) ([#335](https://github.com/nikolai-vysotskyi/trace-mcp/issues/335))
* replace insecure /tmp literal paths in test fixtures with /nonexistent (CodeQL js/insecure-temporary-file [#247](https://github.com/nikolai-vysotskyi/trace-mcp/issues/247)) ([#358](https://github.com/nikolai-vysotskyi/trace-mcp/issues/358))
* resolve CodeQL js/redos and js/insecure-temporary-file alerts in source-reader.ts ([#356](https://github.com/nikolai-vysotskyi/trace-mcp/issues/356))
* resolve mocked project roots via path.resolve in call_project_tool tests ([#360](https://github.com/nikolai-vysotskyi/trace-mcp/issues/360))
* **site:** self-host fonts, fix heading order, contrast, a11y name mismatch ([#347](https://github.com/nikolai-vysotskyi/trace-mcp/issues/347))
* **test:** resolve mocked project paths via path.resolve on Windows (TRA-151) ([#359](https://github.com/nikolai-vysotskyi/trace-mcp/issues/359))


### Performance

* **memory:** batch git commit-lookup in decision staleness verification ([#348](https://github.com/nikolai-vysotskyi/trace-mcp/issues/348))


### Documentation

* add product roadmap (TRA-124) ([#343](https://github.com/nikolai-vysotskyi/trace-mcp/issues/343))
* deep-dive the two flagged 60K+-star entrants (Graphify, Headroom) ([#362](https://github.com/nikolai-vysotskyi/trace-mcp/issues/362))
* document solo-maintainer review model ([#346](https://github.com/nikolai-vysotskyi/trace-mcp/issues/346))
* refresh competitor star counts (verified via GitHub API) ([#344](https://github.com/nikolai-vysotskyi/trace-mcp/issues/344))
* refresh competitor stars, add repo-context-mcp entrant, add profiling tracker (TRA-162) ([#363](https://github.com/nikolai-vysotskyi/trace-mcp/issues/363))
* **security:** document code-scanning alert triage policy ([#350](https://github.com/nikolai-vysotskyi/trace-mcp/issues/350))
* **site:** link docs pages internally, fix sitemap, add llms.txt ([#345](https://github.com/nikolai-vysotskyi/trace-mcp/issues/345))

## [1.47.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.47.0...v1.47.1) (2026-08-16)


### Bug Fixes

* **analytics:** surface _warnings when session data source is unreachable (TRA-76) ([#319](https://github.com/nikolai-vysotskyi/trace-mcp/issues/319))
* **deps:** patch Dependabot alerts reintroduced by packages/app restore ([#309](https://github.com/nikolai-vysotskyi/trace-mcp/issues/309))
* **watcher:** apply .gitignore filtering to file-watcher events (TRA-85) ([#327](https://github.com/nikolai-vysotskyi/trace-mcp/issues/327))


### Chores

* add .gitattributes forcing LF line endings ([#326](https://github.com/nikolai-vysotskyi/trace-mcp/issues/326))

## [1.47.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.46.2...v1.47.0) (2026-08-09)


### Features

* **app:** port the Lattice design system foundation from Codechats, restyle the sidebar shell ([#281](https://github.com/nikolai-vysotskyi/trace-mcp/issues/281))
* **init:** add --scope project|global for MCP config target ([#282](https://github.com/nikolai-vysotskyi/trace-mcp/issues/282)) ([#284](https://github.com/nikolai-vysotskyi/trace-mcp/issues/284))
* **plugin:** add Codex CLI plugin, document one-step install in README ([#278](https://github.com/nikolai-vysotskyi/trace-mcp/issues/278))
* **telemetry:** anonymous opt-out active-install ping (GA4 Measurement Protocol) ([#280](https://github.com/nikolai-vysotskyi/trace-mcp/issues/280))


### Bug Fixes

* **config:** scaffold preset:standard in default global config (TRA-67) ([#305](https://github.com/nikolai-vysotskyi/trace-mcp/issues/305))
* **guard:** distinguish stdio vs http heartbeat, treat 0 sessions as dead ([#301](https://github.com/nikolai-vysotskyi/trace-mcp/issues/301))
* **memory:** drop bare "over" from tech_choice mining pattern (TRA-34) ([#276](https://github.com/nikolai-vysotskyi/trace-mcp/issues/276))
* **memory:** scope mined-session count to project, not global ([#303](https://github.com/nikolai-vysotskyi/trace-mcp/issues/303))
* **memory:** scope session discovery to the target project (TRA-48) ([#293](https://github.com/nikolai-vysotskyi/trace-mcp/issues/293))
* **memory:** stop CLI mine defaulting stricter than the tuned reject floor ([#272](https://github.com/nikolai-vysotskyi/trace-mcp/issues/272))
* **plugin:** bump .codex-plugin manifest versions to match package.json (1.46.2) ([#295](https://github.com/nikolai-vysotskyi/trace-mcp/issues/295))
* **registry:** doctor --fix-interactive handles registry issues too ([#291](https://github.com/nikolai-vysotskyi/trace-mcp/issues/291))
* **registry:** stamp lastIndexed on daemon-driven and CLI index runs (TRA-59) ([#302](https://github.com/nikolai-vysotskyi/trace-mcp/issues/302))
* **topology:** reject and self-heal filesystem-root subproject repo_root ([#273](https://github.com/nikolai-vysotskyi/trace-mcp/issues/273)) ([#275](https://github.com/nikolai-vysotskyi/trace-mcp/issues/275))


### Documentation

* surface benchmark command and clarify synthetic estimate vs real savings ([#283](https://github.com/nikolai-vysotskyi/trace-mcp/issues/283)), closes [#277](https://github.com/nikolai-vysotskyi/trace-mcp/issues/277)


### Chores

* **deps:** bump undici and postcss overrides to close 6 Dependabot alerts ([#300](https://github.com/nikolai-vysotskyi/trace-mcp/issues/300))
* **deps:** ignore better-sqlite3 major bumps (13.x prebuilds segfault) ([#296](https://github.com/nikolai-vysotskyi/trace-mcp/issues/296))

## [1.46.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.46.1...v1.46.2) (2026-07-29)


### Bug Fixes

* **init:** doctor false-positives on CLAUDE.md files that reject a competing tool ([#266](https://github.com/nikolai-vysotskyi/trace-mcp/issues/266))
* **memory:** reject narration noise in mined decisions (title_narration) ([#268](https://github.com/nikolai-vysotskyi/trace-mcp/issues/268)), closes [#17](https://github.com/nikolai-vysotskyi/trace-mcp/issues/17)
* **registry:** doctor --fix/--dry-run clean up stale entries and overlaps ([#267](https://github.com/nikolai-vysotskyi/trace-mcp/issues/267))

## [1.46.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.46.0...v1.46.1) (2026-07-27)


### Bug Fixes

* auto-index unindexed files on get_outline NOT_FOUND miss ([#260](https://github.com/nikolai-vysotskyi/trace-mcp/issues/260))
* **config:** index .cs files at arbitrary .NET project roots ([#242](https://github.com/nikolai-vysotskyi/trace-mcp/issues/242))
* **daemon:** retry transient transport errors in ProxyBackend.send ([#257](https://github.com/nikolai-vysotskyi/trace-mcp/issues/257))
* **init:** hide PowerShell console window in Windows launcher shim
* **quality:** get_changed_symbols base-branch auto-detection for non-main/master repos ([#258](https://github.com/nikolai-vysotskyi/trace-mcp/issues/258))
* **tools:** default preset to standard (~50 tools), not full (~170) ([#259](https://github.com/nikolai-vysotskyi/trace-mcp/issues/259))


### Chores

* **ci:** group github-actions dependabot updates ([#250](https://github.com/nikolai-vysotskyi/trace-mcp/issues/250))
* **deps:** bump postcss to close Dependabot alert [#65](https://github.com/nikolai-vysotskyi/trace-mcp/issues/65) ([#261](https://github.com/nikolai-vysotskyi/trace-mcp/issues/261))
* **deps:** patch 7 open Dependabot alerts via pnpm overrides ([#256](https://github.com/nikolai-vysotskyi/trace-mcp/issues/256))

## [1.46.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.45.3...v1.46.0) (2026-07-07)


### Features

* **init:** add KiloCode, Cline, Antigravity, Kimi MCP client auto-configuration, closes [#76](https://github.com/nikolai-vysotskyi/trace-mcp/issues/76)


### Bug Fixes

* **daemon:** kill the restart war — session parent-death + SIGTERM bounded exit, /health "starting" during any indexing, closes [#236](https://github.com/nikolai-vysotskyi/trace-mcp/issues/236) [#237](https://github.com/nikolai-vysotskyi/trace-mcp/issues/237)

## [1.45.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.45.2...v1.45.3) (2026-07-06)


### Bug Fixes

* **init:** run Windows hooks through hidden PowerShell wrappers (no console flashing), closes [#230](https://github.com/nikolai-vysotskyi/trace-mcp/issues/230)

## [1.45.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.45.1...v1.45.2) (2026-07-06)


### Bug Fixes

* **memory:** tighten mined-decision quality gate (code spans, dangling tails, table remnants), closes [#233](https://github.com/nikolai-vysotskyi/trace-mcp/issues/233)

## [1.45.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.45.0...v1.45.1) (2026-07-06)


### Bug Fixes

* **memory:** reject truncated fragments in session decision mining, closes [#231](https://github.com/nikolai-vysotskyi/trace-mcp/issues/231)

## [1.45.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.44.0...v1.45.0) (2026-07-04)


### Features

* **daemon:** idle project unload, per-connection SQLite memory caps, ancestor watcher restart


### Bug Fixes

* **ai:** auto-detect Ollama embedding dimension + surface embed_repo failures, closes [#223](https://github.com/nikolai-vysotskyi/trace-mcp/issues/223)
* **config:** preserve user-added keys when rewriting a project config section
* **daemon:** close topology.db handle in runSubprojectAutoSync (fd leak)
* **dashboard:** deep-merge PUT /api/settings and preserve JSONC comments, closes [#221](https://github.com/nikolai-vysotskyi/trace-mcp/issues/221)
* **indexer:** electron & filament edges were silently dropped — rewrite + tests (3/3)
* **indexer:** import TSNode locally in language helpers (keep re-export)
* **indexer:** import TSNode locally in language helpers instead of dead re-export
* **indexer:** stop following directory symlinks during file discovery, closes [#218](https://github.com/nikolai-vysotskyi/trace-mcp/issues/218)
* **init:** accept string content in withPs1Bom + align hooks test with BOM write path
* **init:** write .ps1 launcher/hook artifacts with a UTF-8 BOM + ASCII-only templates, closes [#224](https://github.com/nikolai-vysotskyi/trace-mcp/issues/224)
* **tests:** type the unknown config section before member access in jsonc-merge test
* **types:** restore tsc gate (1/3) — core plugin-api types match runtime
* **types:** restore tsc gate (2/3) — mechanical/drift/noise across 38 files


### Performance

* **daemon:** cache registry reads + dedup consultation markers on the hot path


### Refactoring

* **indexer:** extract extractAndPersist from IndexingPipeline (137 -&gt; 115 cyclomatic)
* **memory-scheduler:** extract shared types into a dependency-free leaf module to break the resource-ops cycle
* **memory:** extract MemorySchedulerResourceOps from MemoryScheduler


### Documentation

* **taint-analysis:** reword example comment to avoid self-triggering the SQL-injection scanner


### Chores

* **quality-gates:** calibrate thresholds from today's cleanup + scanner review


### CI/CD

* add tsc --noEmit typecheck gate to prevent type rot

## [1.44.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.43.3...v1.44.0) (2026-07-02)


### Features

* **analysis:** add get_file_health_timeline (complexity+coupling+churn merge)
* **analysis:** add get_graph_timeline (simplified commit-sampling tier)
* **analytics:** track semantic-degraded searches + near-duplicate rephrased queries
* **cfg:** model loop back-edges, loop-exit edges, and try/catch merge nodes
* **daemon:** serve registered subprojects read-mostly (no watcher, ephemeral)
* **daemon:** subproject-aware session binding ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **eval:** health-metric calibration harness + honest triage language
* **iac:** K8s Resource nodes, multi-doc, Kustomize modules, compose build links
* **iac:** resolve Kustomize/compose path-string imports to real manifest nodes
* **memory:** decision staleness verification (Task 3)
* **memory:** hybrid retrieval for decisions + tracked benchmark (Task 9)
* **memory:** progressive disclosure of decisions (Task 12)
* **memory:** search-time heat decay + auto-supersession (Task 11)
* **quality:** SARIF 2.1.0 output for scan_security, detect_antipatterns, check_quality_gates
* **quality:** type-aware taint pruning to cut false positives
* **refactor:** re-enable extract_function with AST free-variable analysis
* **refactor:** rebuild apply_codemod on ast-grep AST engine
* **scip:** SCIP ingestion with scip_resolved edge tier
* **taint:** array-destructuring source + lock-in multi-hop/coercion regressions
* **tools:** register get_federation_impact, get_file_health_timeline, get_graph_timeline


### Bug Fixes

* **cache:** scope pagerank + search caches per-DB (WeakMap), not by db.name
* **cfg:** emit post-nested-block statement as its own node
* **cfg:** stop mis-classifying do-prefixed identifiers as do-while loops
* **codemod:** a pattern with zero matches is success, not an error
* **codemod:** lazy-load @ast-grep/napi so a missing native binding degrades instead of crashing the server
* **daemon:** FK-recovery hard-resets index tables instead of looping
* **extract-function:** stop misclassifying shadowed/multi-return slices, make confidence reflect it
* **hcl:** persist + resolve Terraform module source imports edge
* **indexer:** keep symbols_fts in sync on incremental reindex
* **indexer:** scope indexing to most-specific registered project ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **memory:** break decision-store circular import via shared decision-types
* **memory:** decision retrieval bench script was broken and measuring stale data
* **memory:** fail open when decision verification throws internally
* **registry:** match extensionless language files by basename
* revert 6 dead-code false positives from get_dead_code confidence-1.0 batch
* **sarif:** emit the canonical OASIS $schema URL, not a dead 404
* **security:** eliminate 3x command injection in install-app.ts
* **security:** eliminate command injection in ask --repo git clone
* **security:** validate table identifier before DDL in Vec0Index (CWE-89)
* **session:** tighten unbatched-call hint, broaden tracked tool set
* **taint:** line-aware type pruning to prevent hidden string-injection
* **taint:** propagate taint through string concat and template literals
* **types:** narrow SearchResult | FlatSearchResult before _meta/_near_misses access
* **types:** null-guard decisionStore inside nested closures in memory.ts
* **types:** remove invalid type assertion in updateCallSites
* **types:** replace zod v3 ZodEffects with v4 ZodPipe/ZodTransform
* **types:** widen tsconfig rootDir to repo root to fix TS6059


### Performance

* **ai:** optional sqlite-vec ANN index for vector search
* **analysis:** batch per-period churn queries in getGraphTimeline into one git call
* **analysis:** cross-call cache for buildFileGraph + edge bottlenecks
* **analytics:** replace tool_calls JOIN sessions with IN-subquery filter
* **complexity:** strip strings/comments once per symbol, not twice
* **context:** hoist repeated graph/file loads in context assembly
* **daemon:** grace-TTL release of idle project stores + idle heartbeat backoff
* **db:** add hot-path indexes idx_symbols_parent/exported, idx_edges_resolved (schema v30)
* **indexer:** bulk-create symbol nodes per file batch (2N-&gt;1 statements)
* **indexer:** evict per-batch file content cache to bound in-process RSS
* **memory:** batch decision-verification blob reads via git cat-file --batch
* **memory:** dedupe getStats() on the wake-up hot path
* **memory:** memoize git subprocess spawns in decision verification
* **scoring:** avoid expensive filtered COUNT in PageRank cache-hit check
* **topology:** memoize endpoint-path normalization in linkClientCallsToEndpoints
* **topology:** O(N^2)-&gt;O(N) cross-service edges; fix FK-safe repo removal


### Refactoring

* **api:** split ask-sessions-routes dispatcher into per-route handlers
* **api:** split memory-routes dispatcher into per-route handlers
* **eval:** extract main() helpers in calibrate-health-metrics (F -&gt; D)
* **indexer:** extract FileCollector from IndexingPipeline.collectFiles
* **indexer:** extract RenameDetector from IndexingPipeline.detectRenames
* **lsp:** extract ensureFileOpen/enrichSymbol from enrichLanguage (cyclomatic 11 -&gt; 6)
* **lsp:** extract logging/drain helpers from flushInternal (cyclomatic 10 -&gt; 5)
* **lsp:** extract resolveServers helpers in config.ts (cyclomatic 19 -&gt; 1)
* **memory:** extract MemoOperations from DecisionStore god-class
* **memory:** extract MutationOperations (write-path) from DecisionStore
* **memory:** extract QueryOperations (read-path) from DecisionStore
* **memory:** extract ReviewOperations from DecisionStore
* **memory:** extract SchedulerState + Consolidation ops from DecisionStore
* **memory:** extract SessionOperations from DecisionStore
* **python:** decompose PythonLanguagePlugin.extractClass into helpers (class cyclomatic 153 to 66)
* **server:** decompose installToolGate into tool-gate-helpers (cyclomatic 154 to 26)
* **subproject:** extract contract resolution and source-service lookup in manager
* **subproject:** extract rename detection out of diffSchemas
* **subproject:** extract URL resolution and dedupe line-counting in scanner
* **subproject:** split per-repo search logic out of subprojectSearch
* **tools:** extract get_context_bundle + get_feature_context into navigation/context-tools.ts
* **tools:** extract get_task_context into navigation/task-context-tools.ts
* **tools:** extract point-lookup tools into navigation/lookup-tools.ts
* **tools:** extract search + suggest_queries into navigation/search-tools.ts
* **tools:** hoist memo helpers out of registerMemoryTools closure
* **tools:** reduce registerNavigationTools to thin orchestrator (cyclomatic 183 -&gt; 1)
* **topology:** decompose TopologyStore god-class into per-entity modules (125 -&gt; 49)


### Documentation

* fix CLAUDE.md/AGENTS.md drift (dead path, false-positive tool refs, oversized section)
* reflect shipped gap-closures + adversarial validation findings
* refresh competitor comparison (June 2026) + new entrants


### Tests

* **ai:** add AnthropicProvider unit tests
* **ai:** add ask-shared.ts unit tests (resolveProvider, gatherContext, factories)
* **ai:** add GeminiProvider unit tests
* **ai:** add OnnxProvider unit tests
* **ai:** add OpenAIProvider unit tests
* **api:** characterize ask-sessions-routes HTTP contract before split
* **cli:** add behavioral coverage for clients and check commands
* **cli:** add behavioral coverage for consent, bundles, status commands
* **cli:** add behavioral coverage for preflight, prune, remove commands
* **codemod:** add CI smoke test for @ast-grep/napi native binding resolution
* **eval:** widen MRR baseline tolerance to dataset granularity
* **iac:** adversarial hardening for K8s/Kustomize/compose edge cases
* **lsp:** add unit tests for LspBridge orchestrator
* **lsp:** add unit tests for LspClient JSON-RPC transport
* **lsp:** add unit tests for LspEnrichmentPass
* **lsp:** add unit tests for LspServerManager lifecycle
* **lsp:** add unit tests for symbol &lt;-&gt; LSP position mappers
* **memory:** adversarial supersession non-triggers (Task 11)
* **memory:** end-to-end heat-decay ranking with real timestamps (Task 11)
* **memory:** end-to-end staleness scenarios (file deletion, in-place edit)
* **memory:** progressive-disclosure error handling + content-leak hardening (Task 12)
* **memory:** query_decisions hybrid retrieval wiring at the tool-handler level (Task 9)
* **refactor:** fix extract_function preview fixture to a genuine single-return case
* **refactor:** fix legacy zero-match assertion missed by the targeted re-run
* **subproject:** add behavioral coverage for subproject-helpers.ts


### Chores

* **ai:** remove 5 unused retrieval-mode result interfaces
* **deps:** bump hono 4.12.27 + js-yaml 4.3.0 via pnpm.overrides (security)
* **deps:** declare vite &gt;=8.0.16 override (fs.deny bypass + launch-editor NTLMv2 advisories)
* **deps:** override esbuild &gt;=0.28.1 (fixes dev-server arbitrary file read on Windows)
* **deps:** override undici &gt;=7.28.0 (fixes SOCKS5 proxy pool cross-origin + TLS bypass advisories)
* **deps:** tighten protobufjs override to &gt;=8.6.0 (fixes unknown-field memory amplification + property-shadowing advisories)
* **lsp:** remove TextDocumentPositionParams — orphaned by prior removal
* **plugin:** sync manifest versions to 1.43.4
* **release:** 1.43.4
* remove 5 verified-dead leaf exports
* remove confirmed-dead exports from fresh dead-code sweep
* remove dead extractCashierConfig cascade + WorkspaceResolver
* remove verified dead code (4 symbols, confirmed via search_text)
* **ruby:** remove confirmed-dead filePathToModule and isAllCaps helpers


### CI/CD

* add informational-only quality-gates report job

## [1.43.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.43.2...v1.43.3) (2026-06-27)


### Bug Fixes

* **daemon:** seed initialize frame into swapped-in proxy backends ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))

## [1.43.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.43.1...v1.43.2) (2026-06-25)


### Bug Fixes

* **daemon:** guard POST /api/projects against bare-container roots ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **daemon:** read-only local fallback — stop per-session full re-index ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))


### CI/CD

* **scorecard:** tolerate transient publish-results timeout ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **windows:** drop node_modules cache on cross-platform job to fix realpath EPERM ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))

## [1.43.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.43.0...v1.43.1) (2026-06-16)


### Bug Fixes

* **daemon:** raise auto-spawn timeout 5s-&gt;20s to stop premature local fallback ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **indexer:** skip postprocess on unchanged full reindex ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))

## [1.43.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.42.0...v1.43.0) (2026-06-15)


### Features

* **ai:** harden summarizer against prompt injection + configurable request body
* **hooks:** opt-in strict enforcement tier for the navigation guard
* **indexer:** first-class Astro (.astro) language support
* **indexer:** refine sensitive-file detection (basename + secret-store dirs)
* **lsp:** wire C# into LSP enrichment (csharp-ls auto-detect)
* **release:** publish provenance + get_symbol git-HEAD verification
* **tools:** add check_edit_safe edit-safety preflight


### Bug Fixes

* **daemon:** bounded reinit-retry covers 'Session expired' session loss ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **daemon:** don't auto-register a bare parent dir that only contains projects ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **daemon:** keep /health responsive during warm-up; log shutdown reason
* **daemon:** proxy transparently re-initializes after daemon restart ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **daemon:** rotate daemon.log from inside the running daemon ([#209](https://github.com/nikolai-vysotskyi/trace-mcp/issues/209))
* **deps:** regenerate pnpm-lock.yaml after dependabot group merges
* **server:** process-wide safety net so one stray error doesn't drop the session
* **types:** resolve 3 navigation type errors incl. a latent freshness bug
* **watcher:** stop indexing runtime churn; harden initial indexing; rotate daemon.log
* **windows:** green the nightly cross-platform job


### Performance

* **indexer:** defer full edge resolution to a coalesced reconcile; flag overlapping roots
* **local-backend:** seed session DBs from the shared index; sweep SIGKILL orphans

## [1.42.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.41.3...v1.42.0) (2026-06-08)


### Features

* **init:** preflight checks + verify/doctor hints for first-run ([#124](https://github.com/nikolai-vysotskyi/trace-mcp/issues/124))


### Bug Fixes

* **daemon:** respect explicit opt-out so removed daemon stays gone ([#202](https://github.com/nikolai-vysotskyi/trace-mcp/issues/202))
* **quality:** exclude .env* files from code-smell scanning
* **registry:** doctor reports registry/DB integrity, prune removes stale rows ([#168](https://github.com/nikolai-vysotskyi/trace-mcp/issues/168))
* **topology:** make subproject client-call scan async to unblock the event loop, closes [#198](https://github.com/nikolai-vysotskyi/trace-mcp/issues/198)


### Documentation

* **config:** add stdio vs HTTP setup guide for per-repo and team use
* **project-model:** document one-project-per-session model + serve-http log ([#199](https://github.com/nikolai-vysotskyi/trace-mcp/issues/199))

## [1.41.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.41.2...v1.41.3) (2026-06-01)


### Bug Fixes

* **fastapi:** compose cross-file include_router(prefix=...) mount prefixes

## [1.41.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.41.1...v1.41.2) (2026-06-01)


### Bug Fixes

* **config:** index Python source under app/ and flat layouts by default
* **fastapi:** compose APIRouter(prefix=...) into route URIs
* **fastapi:** resolve Depends(dep) to a symbol-level edge in pass 2
* **impact:** bound get_change_impact output for high-fan-in symbols
* **indexer:** discover nested subproject files per detected workspace
* **init:** comprehensive default config for non-framework / container roots
* **laravel:** compose group prefixes via a recursive route walk
* **laravel:** extract closure and inline-chained routes
* **model:** populate get_model_context for Python SQLModel/Pydantic models
* **monorepo:** detect implicit workspaces under a non-workspace root manifest
* **python:** resolve Celery task.delay()/.apply_async() to the task function
* **python:** resolve type annotations to symbol-level references edges
* **topology:** apply Laravel /api prefix for standalone-indexed services too
* **topology:** don't register Laravel nova-components as separate services
* **topology:** exclude intra-repo calls from the cross-project graph
* **topology:** exclude Vue Router page routes from cross-service endpoints
* **topology:** scan Nuxt $api plugin clients and dynamic API paths
* **topology:** serve Laravel routes/api.php endpoints under /api
* **topology:** skip backend declaration/view/admin files in client scan


### Tests

* **eval:** skip eval-cli smoke runs when the global index is transiently unavailable
* **isolation:** redirect global home to a temp dir so tests can't pollute ~/.trace-mcp
* **topology:** cover /api prefix for repo-relative routes/api.php

## [1.41.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.41.0...v1.41.1) (2026-05-29)


### ⚠ BREAKING CHANGES

* **app:** remove desktop app from core repo (phase E)

### Tests

* remove orphaned app tests from core (source moved to app repo)


### Chores

* **app:** remove desktop app from core repo (phase E)
* release as 1.41.1

## [1.41.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.40.0...v1.41.0) (2026-05-29)


### Features

* **app:** Activity P2 — keyboard nav, baseline deltas, sparkline zoom, file deep-links
* **install:** fetch desktop app from dedicated public dist repo (phase C)


### Bug Fixes

* **app:** add ErrorBoundary so one tab crash no longer blanks the whole window
* **app:** stop Activity feed crashing react-dom via nested &lt;button&gt;


### Refactoring

* **install:** make app distribution repo configurable (split prep, phase A)


### Tests

* exclude packages/app from core test runner (app moved to own repo)

## [1.40.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.39.4...v1.40.0) (2026-05-28)


### Features

* **app:** advanced Activity tab — Tool/AI sub-tabs, search, filters, sessions
* **lsp:** background enricher for incremental LSP edge upgrades


### Bug Fixes

* **app:** exclude test files from renderer typecheck
* **cli:** install menu bar app under --yes / --json / --dry-run
* **indexer,analysis:** suppress phantom SCCs from type-only imports & projected edges
* **intelligence:** 14 correctness/UX/storage fixes across the trace-mcp surface
* **updater:** locate installed .app by bundle id instead of guessing ~/Applications ([#179](https://github.com/nikolai-vysotskyi/trace-mcp/issues/179))


### Performance

* **indexer:** default incremental indexFiles to postprocess=minimal
* **indexer:** gate watcher reindexes through dedup + emit watcher telemetry


### Refactoring

* break 2 small import cycles via shared-module extraction
* break 7 small import cycles + fix latent DTS issues exposed


### Documentation

* **landing:** drop Benchmark section, fix install steps, fix copy button


### Chores

* **deps:** bump qs and protobufjs to patched versions


### Build

* ESM + DTS both clean

## [1.39.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.39.3...v1.39.4) (2026-05-25)


### Bug Fixes

* **app:** stop in-app updater from looping on npm-only outcomes ([#173](https://github.com/nikolai-vysotskyi/trace-mcp/issues/173))
* **db:** use ON CONFLICT DO UPDATE in insertSymbol to keep parent_id FKs valid
* **env:** unify .env secrecy model + provenance gate for tool-managed files ([#172](https://github.com/nikolai-vysotskyi/trace-mcp/issues/172))


### Documentation

* **toon:** standardize TOON description wording and document allowlist


### CI/CD

* add pr-comment workflow that posts impact-report from CI artifact

## [1.39.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.39.2...v1.39.3) (2026-05-24)


### Bug Fixes

* **app:** keep guard mode popover above sibling project rows
* **daemon:** self-heal stale registry + actionable MCP errors ([#168](https://github.com/nikolai-vysotskyi/trace-mcp/issues/168))


### Documentation

* align contributor setup with pnpm packageManager ([#156](https://github.com/nikolai-vysotskyi/trace-mcp/issues/156))

## [1.39.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.39.1...v1.39.2) (2026-05-18)


### Features

* **memory:** extend incremental cursor to provider (Hermes) mining
* **memory:** per-service wake-up scoping + scheduler_state table
* **memory:** persist scheduler state across daemon restarts + prune memo auto-trigger map


### Bug Fixes

* **daemon,app:** break post-update restart loop


### Chores

* release as 1.39.2

## [1.39.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.39.0...v1.39.1) (2026-05-18)


### Features

* **daemon:** background memory scheduler (P1.3) — auto mine + cluster + memo
* **memory:** auto-regenerate memo on write + auto-tune weights in scheduler
* **memory:** close P1.1/P1.2/P2.3/P2.4 close-out TODOs (decoration + retention + cursor knob)
* **memory:** confidence-weight learning from review feedback (P2.5)
* **memory:** export_decisions tool + CLI + optional audit log


### Bug Fixes

* **install:** plist v3 — both generators use launcher shim + post-kickstart health probe


### Chores

* **errors:** silence tsup "err/ok never used" warning via type-only import

## [1.39.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.38.0...v1.39.0) (2026-05-18)


### Features

* **ai:** auto-rebuild embedding index on provider/model mismatch
* **ai:** wire P0.1 auto-rebuild into embed_repo, pipeline, verify_index
* **memory:** add LLM-driven extraction strategy to mine_sessions
* **memory:** hard recall timeout for wake_up / query_decisions / feature_context
* **memory:** incremental cursor for session mining
* **memory:** LLM-driven semantic dedup via consolidate_decisions tool
* **memory:** project memo (L3 orientation digest) — synthesis + tools + wake-up integration
* **memory:** wire decision clusters MCP tools + wake-up topics
* **wake_up:** split response into stable+dynamic regions for prompt-cache friendliness


### Bug Fixes

* **app:** Electron auto-update also refreshes the npm CLI
* **ci:** apply-pending-update strips inherited NO_POSTINSTALL + README count
* **config:** allow "_warnings" in tools.meta_fields enum
* **hooks,evidence,gate:** P3 meta cleanup — coach allowlist, verdict split, visible clamps
* **install:** postinstall enables + bootstraps plist on first install
* **memory:** defensive access to memory.recall config in tool handlers
* **navigation,memory,analysis:** P2 UX/correctness pass on intel surface
* **quality,refactoring,analysis:** P1 false-positive + silent-empty pass
* **refactoring:** P0 safety + correctness pass on apply/plan tools
* **test:** embed-repo fake VectorStore must mirror to symbol_embeddings + re-enable in CI


### Chores

* **gitignore:** ignore .claw/, daemon*.log, run-benchmark.ts (developer-local debris)

## [1.38.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.37.0...v1.38.0) (2026-05-17)


### Features

* **daemon:** memory diagnostics endpoint + AI cancellation + multisink resilience + LocalBackend re-entry guard


### Bug Fixes

* **ai:** commit missing src/ai/abort.ts referenced by anthropic/gemini providers
* **app:** launcher-shim binary resolution instead of PATH-only `which`
* **ci:** postinstall test inherits workflow opt-out env + verbose reporter
* **daemon:** preserve error.message + .codeName when logging failures
* **indexer:** cap extract-worker crash loop with backoff + dedup
* **indexer:** release tree-sitter Tree WASM heap via tree.delete() in every parse path
* **install:** self-healing postinstall writes launcher.env + plist
* **logger:** atomic-rename rotation that survives multi-GB log files
* **test:** updater.test.ts must also clear TRACE_MCP_NO_AUTO_UPDATE in CI
* **test:** updater.test.ts must bypass isDevCheckout like rollback suite
* **updater:** atomic backup + rollback for ENOTEMPTY retry path


### Documentation

* **decision-memory:** document live-capture, review queue, and privacy filter


### Tests

* **tools:** behavioural coverage for dead-exports, untested-exports, and decision-graph tools
* **tools:** behavioural coverage for misc + framework-aware tools
* **tools:** behavioural coverage for planning, intent, and batch tools


### CI/CD

* **bisect:** also exclude src/telemetry/__tests__/** — suspect OtlpSink
* bump cache key to v2 to invalidate poisoned node_modules
* **diag:** add [FILE END] marker to surface the actually-hung file
* **diag:** file-start reporter to identify CI hang culprit
* drop --ignore-scripts from build install so native bindings compile
* drop sharding for 1.38.0 release — reliable single-job test run
* exclude embed-repo behavioural test (pinpointed hang via FILE END diag)
* exclude fixture + xml-plugin test files (1.38 release unblocker)
* exclude integration + daemon test dirs (bisect for CI hang)
* exclude tests/perf/** from per-commit shards
* exclude toon-drift + debounce-abort tests — bisection landed
* shard tests + share build artifact + safety-net timeouts (&lt;3 min target)

## [1.37.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.36.1...v1.37.0) (2026-05-15)


### Features

* **tools:** toon output format for tabular MCP responses (30-60% fewer tokens)


### Bug Fixes

* **analysis:** restore findDuplicateSymbols helper that check_duplication relied on
* **benchmark:** honest synthetic-estimator labelling + tokenizer calibration + multi-sample variance
* **daemon:** cap remaining unbounded long-lived caches and stores
* **daemon:** plug FileWatcher re-entry leak + pass_cache TTL + progress-throttle pruning
* **daemon:** restore /mcp routing for stdio clients + scope teardown to removed projects
* **db:** add v11 domain tables to fresh-DB DDL
* **db:** mirror remaining v11+ migration tables in fresh-DB DDL + parity guard
* **intent:** add missing domains JOINs in getCrossDomainDependencies
* **pipeline:** bound per-project resource accumulation across project lifecycle
* **scoring:** drop stale-prone in-process cache from ranking_pins lookups
* **telemetry:** bound OTLP/Langfuse sink memory under unreachable export endpoint
* **test:** bump bundles searchBundles limit-case timeout to 30s
* **tools:** invert source/target check in get_cross_workspace_impact
* **topology:** apply contractType filter to endpoints in get_api_contract
* **topology:** replace stale fr.* alias with sp.* in client-call queries


### Tests

* **tools:** behavioural coverage for api-contract and service tools
* **tools:** behavioural coverage for compare and suggest tools
* **tools:** behavioural coverage for context and complexity tools
* **tools:** behavioural coverage for corpus and packaging tools
* **tools:** behavioural coverage for cross-domain and edge tools
* **tools:** behavioural coverage for decision lifecycle tools
* **tools:** behavioural coverage for graph-traversal and analysis tools
* **tools:** behavioural coverage for graph/relationship tools
* **tools:** behavioural coverage for health and risk tools
* **tools:** behavioural coverage for history and coupling tools
* **tools:** behavioural coverage for index, embedding, and perf tools
* **tools:** behavioural coverage for ownership and tech-debt tools
* **tools:** behavioural coverage for quality and security tools
* **tools:** behavioural coverage for quality/coverage tools
* **tools:** behavioural coverage for refactoring tools
* **tools:** behavioural coverage for security and refactor tools
* **tools:** behavioural coverage for session and analytics tools
* **tools:** behavioural coverage for session and analytics tools
* **tools:** behavioural coverage for snapshot and maintenance tools
* **tools:** behavioural coverage for subproject and api-surface tools
* **tools:** behavioural coverage for trend and visualization tools
* **tools:** behavioural coverage for workspace and architecture tools
* **tools:** behavioural test coverage for search/get_outline/find_usages/get_change_impact/pin/query_decisions
* **tools:** skip discover_claude_sessions fixture on Windows

## [1.36.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.36.0...v1.36.1) (2026-05-14)


### Bug Fixes

* **daemon:** auto-recover from FK-violating stale data on initial index
* **daemon:** require explicit ?project= when multiple projects registered
* **indexer:** density-based binary detection in isBinaryBuffer
* **retrieval:** search_with_mode passes both `text` and `query` fields
* **test:** bump cli-smoke DB-schema test timeout to 30s for Windows runners
* **test:** skip eval-run smoke cases when project is not indexed
* **test:** widen XML perf guard threshold from 500ms to 1500ms


### Documentation

* release 1.36.0 consistency fixes
* **tools:** align check_claudemd_drift return shape with auditConfig


### Tests

* **db:** pin ranking_pins/pass_cache in fresh-DB schema guard
* **integration:** smoke-test eval CLI list/run/baseline
* **smoke:** MCP-tools end-to-end smoke script for new session tools

## [1.36.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.35.1...v1.36.0) (2026-05-13)


### Features

* **app:** insights tab surfacing drift, pagerank, and risk hotspots
* **app:** notebook scratchpad tab for ad-hoc tool queries
* **daemon:** pipeline-lifecycle SSE events + Electron consumer
* **eval:** code-intelligence benchmark harness with CLI subcommand
* **memory:** remember_decision MCP tool for live agent writes
* **pipeline:** composable Task DAG with idempotency keys
* **pipeline:** persisted task-cache via SQLite pass_cache table
* **presets:** decision-memory quartet on minimal + standard
* **quality:** CLAUDE.md drift detection + check_claudemd_drift tool
* **retrieval:** BaseRetriever protocol foundation with 2 adapters
* **retrieval:** emit routing telemetry from feeling_lucky retriever
* **retrieval:** graph_completion retriever — vector hit + 1-hop expansion
* **retrieval:** named search-mode taxonomy + search_with_mode MCP tool
* **scoring:** ranking pins — user-supplied importance weights for PageRank
* **telemetry:** observability bridge with OTLP and Langfuse sinks


### Bug Fixes

* **ci:** normalize CRLF in DaemonEvent union guardrail for Windows runners
* **ci:** unbreak notebook test under frozen-lockfile + register project before eval indexing
* **telemetry:** wire observability bridge into server bootstrap + ship local OTLP recipe


### Performance

* **indexer:** Phase 4+5+7 — incremental edges, cold-start, telemetry


### Refactoring

* **indexer:** migrate 3 pipeline passes onto Task DAG
* **retrieval:** migrate search MCP tool onto BaseRetriever
* **retrieval:** migrate search_text, search_bundles, search_sessions onto BaseRetriever


### Tests

* **daemon:** pipeline-lifecycle SSE integration test + drift firewall
* **quality:** cover dead_skill_ref and dead_command_ref drift categories


### CI/CD

* **eval:** baseline-regression check + GitHub workflow

## [1.35.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.35.0...v1.35.1) (2026-05-11)


### Bug Fixes

* **daemon:** normalize reindex paths to POSIX so Windows tests + cross-path dedup work


### Performance

* **indexer:** daemon-first reindex, AI-call coalescing, shared/warm worker pool, content-hash gate

## [1.35.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.34.2...v1.35.0) (2026-05-10)


### Features

* **app:** four new tabs — Activity, Memory, Ask v2, Dashboard
* **app:** four tabs v2 — stats, write actions, slash-commands, real metrics
* **memory:** lifecycle hooks, branch-aware decisions, stats modal, filter bar, recall harness
* **memory:** tiered retrieval modes + decision confidence/review queue


### Bug Fixes

* **server:** keep stdin in Buffer mode — setEncoding crashes MCP SDK

## [1.34.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.34.1...v1.34.2) (2026-05-10)


### Bug Fixes

* **ci:** pin npm publish back to npx npm@11 — pnpm provenance flow broken

## [1.34.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.34.0...v1.34.1) (2026-05-10)


### Bug Fixes

* **release:** sync Claude Code plugin manifests with package.json on bump

## [1.34.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.33.0...v1.34.0) (2026-05-10)


### Features

* **ai:** classified provider errors + retry helper with exp backoff
* **ai:** consent gate for outbound LLM provider traffic
* **ai:** detect local LLM endpoints (Ollama / LM Studio / llama.cpp)
* **ai:** one-shot stderr warning before cloud-bound embeddings
* **ai:** per-provider quota / auth circuit-breaker
* **ai:** stamp embedding provider on the index, refuse cross-provider mix
* **ai:** tier-router helper + tier-separated default models
* **analysis:** rank cross-community edges by surprise score
* **communities:** seed Leiden PRNG so community IDs are deterministic
* **communities:** split low-cohesion mega-clusters in a second Leiden pass
* **config:** add TRACE_MCP_DATA_DIR + TRACE_MCP_REPO_ROOT env overrides
* **daemon:** add stdio handshake watchdog
* **daemon:** proxy-backend routes worktree paths to canonical indexed repo
* **db:** verify_index + repair_index MCP tools
* **dead-code:** drop framework entry points from the candidate set
* **dead-code:** seed reachability with package.json#exports entries
* **find_usages:** drop text_matched edges into ambiguously-named targets
* **graph:** add float edge confidence on top of resolution_tier
* **hooks:** guard v0.9 — block bare directory walks + .md doc-tour hint
* **impact,refs:** surface resolution_tier on find_usages and get_change_impact
* **indexer:** add postprocess level knob (full / minimal / none)
* **indexer:** detect file renames by content hash and skip re-extraction
* **indexer:** force-include files declared as package.json entry points
* **indexer:** per-target PID-guard for reindex / embed_repo
* **indexer:** warn when a full reindex shrinks the graph by more than half
* **insights:** add generate_insights_report MCP tool
* **memory:** canonicalise decision file_path to repo-relative on store + query
* **memory:** CorpusBuilder — materialise corpora via packContext
* **memory:** CorpusStore — persistent code-context corpora on disk
* **memory:** privacy filter for mine_sessions strips internal payloads
* **memory:** worktree adoption — mine_sessions files decisions under parent
* **perf:** cooperative yield from heavy CPU loops to keep stdio responsive
* **plugin-api:** support async extractNodes in framework plugins
* **plugin:** add Claude Code plugin manifest for one-step install
* **plugins:** add class-validator, passport, react-table; expand NestJS WS
* **plugins:** add Kafka producer/consumer indexer (Spring, kafkajs, Python)
* **plugins:** index .luau (Roblox Lua) and .qmd (Quarto) files
* **plugins:** index extensionless scripts via #! shebang fallback
* **registry:** add git-worktree probe primitives
* **registry:** worktree-aware project resolution
* **security:** add SSRF guard utility for outbound fetches
* **security:** add wall-clock budget to searchText regex iteration
* **security:** extend git env hardening to predictive + impact paths
* **security:** harden git env in workspace-spawned commands
* **server:** expose project state through six MCP resources
* **server:** sanitize MCP tool output against prompt injection
* **server:** UTF-8 + stdout-guard hardening for the MCP stdio transport
* **session:** Codex CLI session provider for mine_sessions / discover
* **shared:** centralised path accessors + invariant test
* **spring:** enrich @Autowired/constructor metadata with call-site hints
* **ssrf-guard:** add allowPrivateNetworks opt-in for local LLM endpoints
* **subproject:** add a remote repo as a subproject in one shot via git_url
* **tools:** add detail_level=minimal knob on search/get_outline/find_usages
* **tools:** add get_minimal_context — single-call orientation entrypoint
* **tools:** add get_suggested_questions for ranked review checklists
* **tools:** add named graph snapshots + diff for tracking evolution
* **tools:** add traverse_graph BFS walker with token budget
* **tools:** coerce empty-string MCP args to undefined for filter fields
* **tools:** export the dependency graph as GraphML / Cypher / Obsidian
* **tools:** Knowledge Agent MCP surface — build/list/query/delete corpus
* **topology:** cross-project topic tunnels via entity registry
* **utils:** atomicWriteJson helper + apply at all state-file write sites
* **viz:** community-aggregation helper for large-graph visualisation
* **vscode-extension:** on-save reindex extension


### Bug Fixes

* **ai:** classify caller-driven aborts in withRetry as kind=aborted
* **app:** declare @types/node directly so tsc -p tsconfig.main.json works under pnpm
* **config:** atomic write for global JSONC config mutations
* **daemon:** atomic write for PID file + atomic stale-lock takeover
* **daemon:** identity-token PID-reuse guard for daemon lifecycle
* **db:** bound WAL growth and add periodic checkpoint to long-lived stores
* **db:** centralise symbols_fts DDL so repair-fts cannot drift from schema
* **dead-code:** never flag symbols that have any incoming call/ref edge
* **git-worktree:** use fs.realpathSync.native for Win32 8.3-shortname normalisation
* **indexer:** normalize relTarget separators when resolving import edges
* **indexer:** parse tsconfig.json as JSONC to recover path aliases
* **indexer:** serialize register_edit and reindex through the same lock
* **indexer:** suppress shrinkWarning + execFileSync for git rev-parse
* **navigation:** explicit degradation signal for semantic search without AI
* pin zod to 4.3.6 via pnpm.overrides (4.4.x breaks dist/cli.js)
* **refactoring:** normalize result paths to forward slashes for cross-platform consistency
* **resolver:** parse tsconfig.json as JSONC, not strict JSON
* **security:** chmod 0700 on ~/.trace-mcp and 0600 on local SQLite stores
* **security:** keep hook source lookup inside the trace-mcp install tree
* **security:** validate git refs and replace shell-mode execSync with execFileSync
* **security:** validate git_ref before passing to git --branch in subproject_add_repo
* **security:** wire SSRF guard into AI provider fetches and git-clone path
* **ssrf-guard:** import LookupAddress from node:dns instead of node:dns/promises


### Documentation

* bump headline figures to 99% and refresh hero copy
* **confidence:** clarify trigger contract + add SQL-level regression tests
* **readme:** add CI status badge
* update contributor instructions for pnpm


### Tests

* **ci:** align test-side realpath with production native binding
* **ci:** fix 7 baseline Windows-only failures (path separators + 8.3 names)
* cover remaining Windows-runner failures from cross-platform CI
* cover the long-tail Windows-runner failures from cross-platform CI
* **docs:** regression test for numeric README claims + sync stale numbers
* **impact,refs:** cover resolution_tier surfacing
* **markdown:** include .qmd in supportedExtensions assertion
* **perf:** de-flake batched-inserts benchmark across CI runners
* **perf:** re-deflake batched-inserts benchmark — loosen to regression guard
* **perf:** skip batched-inserts benchmark on Windows runner
* **security:** cover hook-source path-traversal validators
* **security:** make path expectations Windows-safe


### Chores

* **app:** migrate packages/app from npm to pnpm
* migrate root package manager from npm to pnpm
* **security:** drop unused restrictHomeDirPerms helper
* **wip:** version-stamp init helper + daemon session change


### CI/CD

* also run on push to master
* switch CI install path to pnpm + add cross-platform test matrix

## [1.33.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.7...v1.33.0) (2026-04-30)


### Features

* **app:** Sprint 1B — per-project guard mode toggle on the project list
* **app:** Sprint 2 — onboarding, coach default, version contract, uninstall
* **guard:** add manual bypass + auto-degradation for unresponsive MCP
* **guard:** Sprint 1A — rich status sentinel + hook v0.8 (modes + stall detection)
* **guard:** v0.9 — doc-tour hint for .md reads in source dirs + deny ls on source paths
* **plugins:** add Anthropic (Python + npm) and react-router coverage
* **retrieval:** output-token efficiency phases 1-5


### Bug Fixes

* **app:** open Request links in default browser via shell.openExternal
* **app:** show "Restart to install" after npm-install update
* **guard:** close retry-bypass loophole, add heartbeat fallback


### Documentation

* **landing:** tighten hero CTA, add trust line, reword metrics


### Chores

* **guard:** cross-platform hook resolution + Sprint 2 cleanups

## [1.32.7](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.6...v1.32.7) (2026-04-29)


### Features

* **app:** MCP Clients screen — show "Update" when on-disk entry drifted
* **init:** generic per-client config status + `trace-mcp clients status`


### Bug Fixes

* **daemon:** keep registered projects on graceful shutdown
* **landing:** tighten hero, lift red CTA above the fold, move metrics to proof strip
* **mcp:** keep trace-mcp tools eager in Claude Code via alwaysLoad


### Chores

* release 1.32.7

## [1.32.6](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.5...v1.32.6) (2026-04-29)


### Bug Fixes

* **app:** augment PATH + prefer existing node version for in-app updates

## [1.32.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.4...v1.32.5) (2026-04-28)


### Bug Fixes

* **daemon:** auto-register project on first MCP connect

## [1.32.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.3...v1.32.4) (2026-04-28)


### Bug Fixes

* **cli:** import detectGuardHook + detectProject + missing types in init

## [1.32.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.2...v1.32.3) (2026-04-28)


### Bug Fixes

* **cli:** import detectMcpClients in init command
* **install:** drop simple-git-hooks from postinstall

## [1.32.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.1...v1.32.2) (2026-04-28)


### Bug Fixes

* **app:** coalesce remaining res.statusCode → number ?? 0 ([#116](https://github.com/nikolai-vysotskyi/trace-mcp/issues/116))

## [1.32.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.32.0...v1.32.1) (2026-04-28)


### Bug Fixes

* **app:** drop duplicate resolveNpmBin/Root + tighten statusCode types ([#115](https://github.com/nikolai-vysotskyi/trace-mcp/issues/115))


### Chores

* **landing:** bump 'up to 97%' to 'up to 99%' in remaining copy

## [1.32.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.31.0...v1.32.0) (2026-04-28)


### Features

* **docs:** full SEO meta, favicon set from electron tray icon, PWA manifest
* **homepage:** mobile above-the-fold CTA, trust badges, red primary CTA
* **init:** add AMP, Warp, Factory Droid MCP clients ([#111](https://github.com/nikolai-vysotskyi/trace-mcp/issues/111))
* recomputation narrative + knowledge-graph markdown indexing ([#112](https://github.com/nikolai-vysotskyi/trace-mcp/issues/112))


### Bug Fixes

* **homepage:** eliminate horizontal scroll on mobile
* **landing:** collapse hero to single column on mobile
* **landing:** mobile hero — make 40–50% the lead metric with a value-prop label
* **landing:** mobile hero — promote 99% as the single hero metric
* **landing:** mobile overflow on use cases grid and install terminal
* **landing:** split 'up to' off the giant Doto numeral on mobile
* **merge:** drop duplicate imports + restore missing path import ([#113](https://github.com/nikolai-vysotskyi/trace-mcp/issues/113))


### Documentation

* **homepage:** restructure around "code intelligence layer for AI agents" positioning
* **landing:** drop pilot CTAs, send users straight to install/repo
* **positioning:** reframe as optimization layer for LLM apps, honest token numbers
* **readme:** add Star History chart


### Chores

* **ci:** hold off on electron major bumps
* **ci:** hold off on vite + plugin-react major bumps in app
* **ci:** hold off on web-tree-sitter minor/major bumps
* **ci:** ignore major bumps for @types/node
* **ci:** include chore/ci/build in release-please changelog
* **deps:** bump typescript to 6.0.3 (root + app) ([#103](https://github.com/nikolai-vysotskyi/trace-mcp/issues/103))
* **deps:** bump zod from 3.24 to 4.3.6 ([#105](https://github.com/nikolai-vysotskyi/trace-mcp/issues/105))
* **security:** bump electron to 41.3.0, drop stale pnpm-lock ([#109](https://github.com/nikolai-vysotskyi/trace-mcp/issues/109))
* **tooling:** introduce Biome as formatter (root) ([#110](https://github.com/nikolai-vysotskyi/trace-mcp/issues/110))


### CI/CD

* **release:** sign Electron release artifacts with SLSA provenance ([#108](https://github.com/nikolai-vysotskyi/trace-mcp/issues/108))
* **security:** add CodeQL, Semgrep, OSSF Scorecard, Dependabot
* **security:** pin all GitHub Actions by SHA, add top-level read perms

## [1.31.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.30.0...v1.31.0) (2026-04-24)


### Features

* **init:** Hermes Agent as a supported MCP client
* **session-providers:** Hermes Agent session provider + SessionProvider interface


### Bug Fixes

* **updater:** skip auto-update in dev checkouts


### Refactoring

* **init:** extract shared md-block helper from claude-md.ts


### Documentation

* **benchmark:** update with v1.30 results (92.8% reduction)

## [1.30.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.29.0...v1.30.0) (2026-04-23)


### Features

* **ai:** add Vertex AI and Voyage providers, retrieval task hint
* **analysis:** symbol-level bottlenecks + Stress Test hotspots UI
* **plugins:** add aws-s3 / supabase / sortable, Laravel sub-plugins, expanded coverage


### Bug Fixes

* **code-smells:** skip markdown and other non-code files
* **darwin:** prime amfid for prebuilt native modules


### Refactoring

* **plugin-api:** add PluginRegistry.createWithDefaults factory


### Documentation

* **plan:** session-providers implementation plan

## [1.29.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.28.0...v1.29.0) (2026-04-22)


### Features

* **analysis:** edge bottlenecks + app Quality tab + bottleneck graph overlay
* **plugins:** add ioredis, jose, nodemailer, redis-py, gunicorn, uvicorn plugins
* **plugins:** expand php-ecosystem coverage to 12 more packages
* **quality:** add debug-artifact smell, size/complexity antipatterns, AST clone detector
* **server:** add tools.agent_behavior config for discipline rules
* **subproject:** cross-service endpoint literal scan + Nuxt/httpx/aiohttp/urllib


### Bug Fixes

* **ai:** stamp embedding model+dim and reindex on mismatch
* **app:** harden pending-update lifecycle
* **env-indexer:** strip **/.env* patterns from fast-glob ignore list
* **hooks:** exempt .env.example/.env.sample templates from guard


### Documentation

* add Max-tier agent behavior, app gallery, and refreshed comparisons

## [1.28.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.27.0...v1.28.0) (2026-04-21)


### Features

* **plugins:** add Python ecosystem integration plugins


### Bug Fixes

* **indexer:** resolve asset imports and TS re-exports across the graph


### Performance

* **app:** custom FPS overlay + disable halo to lift graph FPS
* **app:** re-enable GPU compositing for graph explorer
* **app:** upgrade cosmos.gl to 3.0 beta and rework label placement

## [1.27.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.26.0...v1.27.0) (2026-04-20)


### Features

* **app:** open selected graph node in installed IDE


### Bug Fixes

* **app:** robust Update button with scratch cleanup, --force, and visible errors
* **build:** bundle deps via createRequire to survive spaced install paths
* **postinstall:** match new release asset naming (-arm64-mac.zip / -mac.zip)
* **updater:** pre-clean scratch dirs and back off on repeated failures

## [1.26.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.25.0...v1.26.0) (2026-04-20)


### Features

* **ai:** per-capability gates and empty-string config hygiene
* **app:** Ollama control panel in Settings
* **app:** tinted edge colors and camera-interaction lock in graph explorer
* **init:** stable launcher shim for MCP registration


### Bug Fixes

* **app:** capture streaming buffer before setState in AskTab
* **daemon:** launchd bootstrap/kickstart + startup health wait
* **db:** idempotent file upsert via ON CONFLICT
* **init:** drop stale {{tool_name}} template and clean up legacy hooks


### Documentation

* add dark-mode graph screenshot and refresh app images


### Tests

* **launcher:** accept either probe failure on CI

## [1.25.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.24.0...v1.25.0) (2026-04-18)


### Features

* **app:** graph explorer expansion and renderer UI polish
* **app:** hardened staged auto-update with SHA-256 + Gatekeeper
* **daemon:** unified lifecycle, idle auto-exit, and subdir→parent routing
* **indexer:** isolate workspaces in framework and file-projection edges
* **viz:** derive community labels from dominant path prefix


### Performance

* **indexer:** parallel file extraction via worker pool


### Documentation

* README refresh, desktop app section, comparisons page

## [1.24.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.23.1...v1.24.0) (2026-04-17)


### Features

* add landing page for trace-mcp.com
* **ai:** track AI request activity + rename ollama default model
* **app:** GPU-accelerated graph explorer (cosmos.gl)
* **blade:** extract script src asset references
* **daemon:** unified stdio session with proxy⇄full auto-switching
* **indexer:** phantom externals + file-level projection + TS call/type edges
* js-viz (Chart.js/vue-chartjs/marked) + php-ecosystem (symfony-dom-crawler/google-apiclient/laravel-ai) plugins
* **landing:** add ASK/GET examples, cross-language edge diagram, FAQ, use cases
* **laravel:** medialibrary + eloquent-sortable + composer Package Discovery
* **nextjs:** file-based entry point edges for App/Pages Router + metadata
* Nuxt 3/4 entry points, custom prefix parsing, improved detection
* **nuxt:** middleware/layout/plugin/route auto-registration edges
* PHP call graph resolver — symbol-level calls/heritage edges
* PHP property and constant access edge resolution
* PHP type-aware call resolution + class references
* scan Blade templates for PHP function calls + workspace-aware resolution
* structural member_of edges + class-fallback for unresolved methods
* Vue dynamic component references via TS/JS/Vue content scanning
* **vue:** Laravel Nova + Blade component entry points, SSR marker


### Bug Fixes

* **db:** schema v20 backfills seed edge types on existing DBs
* eliminate client call scanner false positives
* **init:** detect running Claude Desktop to avoid config overwrite
* **landing:** dynamic version from npm registry + terminal whitespace
* **landing:** improve readability — body text uses primary, headings beefed up
* make dir argument optional in index command, default to cwd
* self-first endpoint matching for client calls
* strict project_group isolation — ungrouped services no longer leak
* workspace assignment on fast path + broader default include patterns
* workspace naming, parent DB route fallback, and client_calls FK migration


### Refactoring

* community labels show dominant dir, pack-context models/feature-scope use FTS
* redesign landing page in Nothing design system

## [1.23.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.23.0...v1.23.1) (2026-04-15)


### Bug Fixes

* **app:** remove unused trace-mcp runtime dependency

## [1.23.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.22.0...v1.23.0) (2026-04-15)


### Features

* add Anthropic, Gemini, and OpenAI-compatible AI providers
* add PHP import edge resolver for use statement resolution
* add service group management UI and API
* **app:** add model-select and multiselect controls for AI settings


### Bug Fixes

* add workspace isolation to PHP import resolver
* isolate cross-service endpoint matching by project_group
* prevent topology contract duplication, false endpoints, and stale edges


### Tests

* add tests for topology fixes and PHP import resolver

## [1.22.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.21.2...v1.22.0) (2026-04-15)


### Features

* add MCP ToolAnnotations to all tools for Glama TDQS scoring
* add security context export for MCP server analysis
* add stdio proxy mode and lifecycle management
* redesign AskTab with provider setup CTA and settings deep-linking


### Bug Fixes

* add pre-flight check in GraphExplorer to prevent raw error display
* match LICENSE text to SPDX Elastic-2.0 canonical template
* move frameRequested declaration before first use in visualize
* remove extra text from LICENSE for exact SPDX template match
* split license into standard ELv2 + ethical addendum
* unset ELECTRON_RUN_AS_NODE in electron dev script
* use valid SPDX license identifier for Elastic-2.0


### Documentation

* add usage guidelines and output format to all tool descriptions

## [1.21.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.21.1...v1.21.2) (2026-04-14)


### Bug Fixes

* **ci:** pass --repo to gh commands in release notes step

## [1.21.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.21.0...v1.21.1) (2026-04-14)


### Bug Fixes

* sync lock file and make serve the default command

## [1.21.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.20.1...v1.21.0) (2026-04-14)


### Features

* **ai:** add streaming inference and ask command with code context
* **analytics:** expand known-packages catalog with deprecation tracking
* **app:** add Windows platform support with custom tab bar and installer
* **app:** extract daemon-lifecycle module and auto-start daemon from tray
* **lang:** add 10 new language plugins (Ada, Apex, D, Nim, Pascal, PL/SQL, PowerShell, Solidity, Tcl, VHDL)
* **lang:** enhance regex-base with scope tracking, doc comments, and multi-line signatures
* **lang:** improve regex-based plugins for Clojure, COBOL, Common Lisp, and 7 others
* rename "federation" to "subproject" across entire codebase
* **server:** add compact_schemas option to reduce tool schema token overhead

## [Unreleased]

### Breaking Changes

* **rename: "federation" → "subproject"** — The concept formerly called "federation" is now "subproject". A subproject is any working repository that is part of your project's ecosystem: microservices, frontends, backends, shared libraries, CLI tools, etc. This affects:
  - CLI: `trace-mcp federation` → `trace-mcp subproject` (alias `sub`)
  - MCP tools: `get_federation_graph` → `get_subproject_graph`, `get_federation_impact` → `get_subproject_impact`, `federation_add_repo` → `subproject_add_repo`, `federation_sync` → `subproject_sync`, `get_federation_clients` → `get_subproject_clients`, `visualize_federation` → `visualize_subproject_topology`
  - Config: `topology.auto_federation` → `topology.auto_discover`
  - REST API: `/api/projects/federation` → `/api/projects/subprojects`
  - DB table: `federated_repos` → `subprojects` (auto-migrated)
  - Source directory: `src/federation/` → `src/subproject/`

## [1.20.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.20.0...v1.20.1) (2026-04-13)


### Bug Fixes

* resolve SQLite migration crashes and daemon PATH for launchd

## [1.20.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.19.0...v1.20.0) (2026-04-13)


### Features

* add Class Hierarchy Analysis (CHA) for polymorphic call resolution ([#55](https://github.com/nikolai-vysotskyi/trace-mcp/issues/55))


### Bug Fixes

* align get_tests_for with graph test_covers edges ([#56](https://github.com/nikolai-vysotskyi/trace-mcp/issues/56))
* exclude CLI entry points from get_dead_exports false positives ([#53](https://github.com/nikolai-vysotskyi/trace-mcp/issues/53))
* resolve method calls on parameter-annotated instances ([#54](https://github.com/nikolai-vysotskyi/trace-mcp/issues/54))

## [1.19.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.18.0...v1.19.0) (2026-04-12)


### Features

* add decision memory system for cross-session knowledge
* add Filament and Electron framework plugins
* add move, change-signature, and plan-refactoring tools
* add technology coverage, service management, and UI improvements
* scope federations to projects with auto-discovery


### Bug Fixes

* update tool registrations and fix visualize test assertions


### Documentation

* update documentation for refactoring tools and decision memory

## [1.18.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.17.0...v1.18.0) (2026-04-12)


### Features

* pin app to macOS Dock after install


### Bug Fixes

* include assets and icon in electron-builder package files

## [1.17.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.16.1...v1.17.0) (2026-04-12)


### Features

* default to max enforcement level, add install-app CLI command with retry


### Bug Fixes

* handle nullable topoStore in visualize tool

## [1.16.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.16.0...v1.16.1) (2026-04-12)


### Bug Fixes

* package.json
* resolve TypeScript errors in visualize modules

## [1.16.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.15.2...v1.16.0) (2026-04-12)


### Features

* add CORS headers to HTTP server for Electron renderer


### Bug Fixes

* exclude vendor dirs from graph visualization and clear state on error
* simplify artifact upload glob and remove redundant arch from yml

## [1.15.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.15.1...v1.15.2) (2026-04-12)


### Bug Fixes

* correct electron-builder artifact glob for macOS zip upload

## [1.15.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.15.0...v1.15.1) (2026-04-12)


### Bug Fixes

* consolidate electron-builder config to prevent asar packaging failure

## [1.15.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.14.1...v1.15.0) (2026-04-12)


### Features

* add --granularity, --symbol-kinds, --hide-isolated flags to CLI visualize
* async DB + pytest integration plugins
* clean topology data (federation, services) on project removal
* daemon mode — multi-project serve-http with REST API, SSE events, and stdio daemon awareness
* Electron app — auto-updater, GPU crash recovery, file browser, federation panel
* Electron app — redesigned icons, settings UI overhaul, clients tab, graph explorer improvements
* federated graph visualization, session landmarks, daemon client naming
* get_untested_symbols tool + per-symbol test reach in change impact
* graph visualization — light/dark theming, minimap, BFS highlight depth
* implicit workspace detection + per-workspace framework plugin activation
* LSP enrichment — 4-tier edge resolution confidence, schema v19, SQLite batch chunking
* menu bar app — Electron tray app, installer, init wizard integration, CI release workflow
* Next.js plugin — optional catch-all routes, 2-level intercepting routes, route segment config, use client/cache directives
* Next.js plugin — src/ prefix support, new file conventions (forbidden, unauthorized, metadata, instrumentation, proxy)
* ONNX local embeddings + Signal Fusion search — zero-config semantic search with multi-channel WRR ranking
* post-update migrations — auto-migrate hooks, config, CLAUDE.md, and reindex after version change
* Python language support — edge resolvers, CFG patterns, visibility, docstrings
* symbol-level graph, isolated-node filter, monorepo federation fix
* workspace-aware module resolution + config exclude normalization


### Bug Fixes

* replace dynamic await import() with static http import in postinstall-app.mjs
* set renders_component edge type category to 'nuxt' in NuxtPlugin
* visualize_graph file mode now seeds by symbol nodes, collapses to file edges


### Performance

* eliminate redundant queries in graph visualization


### Refactoring

* extract setupProject, add REST API endpoints, consolidate CI
* extract shared resolveSymbolInput utility, improve tool robustness


### Documentation

* update README, CLAUDE.md, configuration, and MCP instructions for LSP, ONNX, Signal Fusion, untested symbols

## [1.14.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.14.0...v1.14.1) (2026-04-09)


### Refactoring

* Improve project root detection logic

## [1.14.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.13.0...v1.14.0) (2026-04-09)


### Features

* add workspace/monorepo fallback with deep glob patterns when root has no direct source files


### Bug Fixes

* use result.isErr() instead of result.ok for neverthrow Result check

## [1.13.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.12.0...v1.13.0) (2026-04-09)


### Features

* add auto-updater with configurable check interval
* add budget defaults, improve analytics and tool-gate
* add confidence levels and methodology disclosure to analytical tools
* add discover_claude_sessions for multi-project federation
* add git worktree support, visualize CLI command, and auto-update serve flow
* add pack-context strategies (core_first, compact) and budget reporting
* add plan_turn opening-move router with insertion-point suggestions
* add semantic search modes, LRU result cache, and embed_repo tool
* add skills directory with trace-mcp usage guides
* enrich empty-result evidence with isolation verdict and relation tool suggestions
* refactor Dart plugin and improve CSS/JSON/YAML/Python/Kotlin language plugins
* refactor federation manager into focused modules
* upgrade hooks to v0.6.0 with per-session repeat-read dedup


### Bug Fixes

* remove DENY_MARKER cycle from guard hook, write initial state on first deny
* swap stat order in file_mtime to prevent multi-line output on Linux


### Refactoring

* remove file-watcher module


### Documentation

* update README with new tools and feature highlights

## [1.12.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.11.0...v1.12.0) (2026-04-07)


### Features

* add configurable file logging with rotation
* add decorator/annotation extraction and filtering
* add Laravel Horizon, Cashier, Scout, and Socialite plugins
* add Tailwind CSS integration plugin
* expand project root markers, add progress tables, improve evidence


### Documentation

* update README comparison table for accuracy

## [1.11.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.10.0...v1.11.0) (2026-04-07)


### Features

* add recursive multi-project technology coverage detection


### Refactoring

* Improve project root detection logic

## [1.10.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.9.0...v1.10.0) (2026-04-07)


### Features

* add CI project-aware reports with domain, ownership, and deployment analysis


### Refactoring

* extract federation manager helper methods
* extract indexer pipeline and file-persister helper methods


### Tests

* add topology DB and contract parser tests

## [1.9.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.8.0...v1.9.0) (2026-04-07)


### Features

* add advanced .traceignore
* add federation schema diffing, contract versioning, and federated search
* add Junie, JetBrains AI Assistant, and Codex MCP client support
* add server PID tracking, improved status output, and tweakcc integration
* migrate 16 language plugins from regex to tree-sitter


### Refactoring

* extract Laravel edge resolvers into sub-modules


### Documentation

* strengthen apply_codemod enforcement rule in CLAUDE.md
* update benchmarks to 11 categories and refresh tool counts to 120+


### Tests

* add server tool-gate, explored-tracker, and consultation-markers tests

## [1.8.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.7.0...v1.8.0) (2026-04-07)


### Features

* add JSONC-safe config read/write with migration support


### Performance

* optimize context bundle token efficiency

## [1.7.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.6.1...v1.7.0) (2026-04-07)


### Features

* add benchmark scenarios for find_usages, context_bundle, type_hierarchy, tests_for
* add indexing progress tracking with CLI status/remove commands
* block Agent(Explore) subagents in guard hook v0.5.0
* seed JSONC config template with all parameters on first run
* support async extractSymbols in LanguagePlugin interface


### Bug Fixes

* align benchmark SQL with normalized edge_types table
* correct TypeScript typing in hook entry filter callback
* update prompt templates to match current API response shapes


### Documentation

* add tweakcc system prompt routing guide
* expand CLAUDE.md with Agent anti-pattern table and Read-before-Edit optimization

## [1.6.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.6.0...v1.6.1) (2026-04-06)


### Bug Fixes

* deduplicate trigram batch by symbolId to prevent INSERT OR REPLACE conflicts
* skip missing child directories in multi-root workspace builds
* wrap CLI upgrade operations in try/catch for graceful error handling

## [1.6.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.5.4...v1.6.0) (2026-04-06)


### Features

* add apply_codemod tool for bulk regex find-and-replace
* add multi-root project support


### Refactoring

* migrate from native tree-sitter to web-tree-sitter WASM

## [1.5.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.5.3...v1.5.4) (2026-04-06)


### Refactoring

* Update hook finding logic

## [1.5.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.5.2...v1.5.3) (2026-04-06)


### Bug Fixes

* **ci:** use npx npm@11 for publish instead of global npm upgrade

## [1.5.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.5.1...v1.5.2) (2026-04-06)


### Bug Fixes

* **ci:** move TSUP_TARGET to job-level env and install latest npm for OIDC

## [1.5.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.5.0...v1.5.1) (2026-04-06)


### Bug Fixes

* **ci:** set node22 tsup target for npm OIDC publish compatibility

## [1.5.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.4.1...v1.5.0) (2026-04-06)


### Features

* add .traceignore support and shared ignore-pattern parser
* add AI concurrency config, expand known packages, simplify CI
* add consultation markers, explored tracker, and guard hook v0.4.0
* add duplication checking guidance to tools and instructions
* add memory leak detector and inter-procedural taint analysis
* add session dedup, resume, and adaptive token budget
* add session snapshot, precompact hook, and worktree hooks
* enhance init with competing tool cleanup and error handling


### Bug Fixes

* **ci:** improve risk scoring and split code/non-code file sections
* **ci:** use last release tag as base for impact report
* improve dead export detection accuracy
* store original export names in import specifiers across all languages


### Refactoring

* extract pipeline file persistence and edge resolution
* extract server tool registration into modular register files
* extract shared test utilities into tests/test-utils.ts
* extract Store into repository pattern
* narrow export visibility and minor cleanups across codebase
* remove dead code and narrow export visibility
* reorganize source tree into domain subdirectories


### Documentation

* add token reduction stat to README tagline
* update README with comparison tables, benchmarks, and .traceignore


### Tests

* add tests for init, runtime, tools, and AI pipeline
* expand conflict-detector coverage with fixture-based tests

## [1.4.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.4.0...v1.4.1) (2026-04-05)


### Bug Fixes

* **ci:** upgrade to Node 24 and conditionally upgrade npm

## [1.4.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.3.1...v1.4.0) (2026-04-05)


### Features

* add token optimization guidance to server instructions and hints

## [1.3.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.3.0...v1.3.1) (2026-04-05)


### Bug Fixes

* **ci:** restore npm upgrade for Trusted Publishing OIDC support

## [1.3.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.2.2...v1.3.0) (2026-04-05)


### Features

* add 10 integration plugins (mcp-sdk, raw-sql, commander, tree-sitter, etc.)
* enriched change impact with risk scoring, breaking changes, and diff-aware mode
* reduce tool calls and token waste across 7 optimizations
* safer conflict resolution — comment-out instead of delete, scope to selected clients
* scan .github/workflows in project context discovery
* token efficiency improvements + .env security guard
* Windows support for guard and reindex hooks


### Bug Fixes

* **ci:** bump Node from 20 to 22 to fix tsup DTS build

## [1.2.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.2.1...v1.2.2) (2026-04-05)


### Bug Fixes

* **ci:** auto-trigger CI on release-please PR branches

## [1.2.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.2.0...v1.2.1) (2026-04-05)


### Bug Fixes

* merge import specifiers on conflict instead of silently dropping
* restore parseError used by 20 language/integration plugins

## [1.2.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.1.0...v1.2.0) (2026-04-05)


### Features

* add analytics system with benchmarks and session tracking
* add bundle management, file watcher, and health check CLI
* add claw-code MCP client support
* add quality gates, taint analysis, and evidence tools
* integrate new features into server, CLI, and config


### Bug Fixes

* **ci:** support impact reports for release-please auto-PRs


### Performance Improvements

* optimize indexer with concurrent extraction and FTS5 batch mode

## [1.1.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.11...v1.1.0) (2026-04-05)


### Features

* add code smells scanner, consolidate imports, improve tool routing docs

## [1.0.11](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.10...v1.0.11) (2026-04-05)


### Bug Fixes

* **deps:** suppress tree-sitter peer dependency warnings
* **server:** remove duplicate plan_batch_change tool registration

## [1.0.10](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.9...v1.0.10) (2026-04-05)


### Bug Fixes

* **db:** add missing workspace/is_cross_ws columns in migration v9

## [1.0.9](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.8...v1.0.9) (2026-04-05)


### Bug Fixes

* **ci:** upgrade npm for Trusted Publishing OIDC support (requires &gt;=10.9.2)

## [1.0.8](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.7...v1.0.8) (2026-04-05)


### Bug Fixes

* **ci:** restore registry-url for npm OIDC auth

## [1.0.7](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.6...v1.0.7) (2026-04-05)


### Bug Fixes

* **ci:** remove registry-url to let npm use OIDC for Trusted Publishing

## [1.0.6](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.5...v1.0.6) (2026-04-05)


### Bug Fixes

* **ci:** use npm Trusted Publishing (OIDC) instead of NPM_TOKEN

## [1.0.5](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.4...v1.0.5) (2026-04-05)


### Bug Fixes

* **ci:** sync package-lock.json with fastest-levenshtein dependency

## [1.0.4](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.3...v1.0.4) (2026-04-05)


### Bug Fixes

* **ci:** add .npmrc with legacy-peer-deps for tree-sitter conflicts

## [1.0.3](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.2...v1.0.3) (2026-04-05)


### Bug Fixes

* **ci:** chain publish job to release-please via outputs

## [1.0.2](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.1...v1.0.2) (2026-04-05)


### Bug Fixes

* **ci:** trigger publish on GitHub Release instead of tag push

## [1.0.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v1.0.0...v1.0.1) (2026-04-05)


### Bug Fixes

* fix allowList key casing in .clabot for cla-assistant

## [1.0.0](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v0.1.1...v1.0.0) (2026-04-05)


### ⚠ BREAKING CHANGES

* get_task_context replaces manual chaining of search → get_symbol → get_context_bundle as the recommended workflow for AI agents starting work on a task. Server instructions updated to route agents to this tool first.

### Features

* add 23 new analysis tools — control flow, dataflow, SBOM, security, co-changes, history
* add 24 new language plugins and improve existing parsers
* add get_task_context — graph-aware context engine for AI agents
* CI/PR change impact reports — blast radius, risk scores, test gaps
* doctor command, conflict detection, init improvements
* enhance existing tools — call-graph, components, events, flow, introspect, model
* federation system — cross-repo graph linking and fuzzy search
* PostToolUse auto-reindex hook + index-file command
* runtime improvements, session tracking, savings telemetry, prompt system

## [0.1.1](https://github.com/nikolai-vysotskyi/trace-mcp/compare/v0.1.0...v0.1.1) (2026-04-04)


### Features

* 11 self-development MCP tools + TypeScript heritage graph + ESM import resolution
* 15 new analysis tools — graph, git, complexity, dead code, rename safety
* 34 new language plugins + version feature detection
* 5 new MCP tools + search async upgrade
* add monorepo support, external plugins, E2E tests
* add NestJS, Next.js, Express framework plugins
* add optional AI semantic search (Ollama + vector store)
* **ai:** OpenAI embedding provider
* call graph tests, hybrid search tests, seed edge types fix, PageRank cache fix
* core infra — TS heritage extraction, store introspection, watcher debounce
* DB schema v12, BM25 tuning, pipeline batching, binary/gitignore filtering
* expand MCP server — 30+ new tool registrations, improved descriptions
* file watcher + hot-reload indexing in CLI
* Gin, Echo, Angular, Svelte integration plugins
* global config, project registry, CLI init/add/upgrade commands
* Laravel sub-plugins, new tools, Expo Router, integration tests
* **laravel:** Filament v3 plugin — resources, panels, widgets, relation managers
* **laravel:** Livewire v2/v3 plugin integration
* Mongoose, Sequelize, React Native plugins + 4 new tools
* Nova, Expo Router, find_references + integration tests
* organize integration plugins into category subdirectories
* perf optimizations, Java extends fix, new plugins (Go/Kotlin/Rails/Zod)
* predictive intelligence, intent classification, runtime tracing, topology
* Prisma, TypeORM, Drizzle, GraphQL plugins + ORM e2e tests
* Python ecosystem — Django, Flask, FastAPI, Celery, DRF, Pydantic, SQLAlchemy
* reorganize plugin system — versioned languages, categorized integrations
* security hardening, batch DB ops, dependency graph, dead export detection
* Spring/Rails plugins, platform-specific RN edges, expanded dynamic tool registration
* testing framework plugin + edge types for test coverage analysis
* tRPC, Fastify, Socket.io, Zustand, React plugins + Django registration + fixes
* wire EmbeddingPipeline into CLI serve command
* zustand/redux state tool, security utils, dead-exports/references/hierarchy tests


### Bug Fixes

* add missing handler/metadata fields to RouteRow and null-check file_id
* align n8n plugin tests with current implementation
* Inertia edge resolution + integration tests exposing real bugs
* Kotlin heritage regex + Go/n8n/tRPC improvements
* ORM-specific edge type resolution in pipeline

## [0.1.0] — 2026-04-04

### Added

- **Core engine** — TypeScript AST parser, dependency graph builder, SQLite-backed symbol store
- **MCP server** with 15+ tools: `search`, `get_symbol`, `get_call_graph`, `get_change_impact`, `find_usages`, `get_feature_context`, `get_tests_for`, `get_project_map`, and more
- **CLI** with `index`, `serve`, and `watch` commands
- **File watcher** — hot-reload indexing with debounce

#### Language plugins
- **TypeScript/JavaScript** — heritage extraction, ESM import resolution
- **Python** — Django, Flask, FastAPI, Celery, DRF, Pydantic, SQLAlchemy
- **Go** — version-aware feature detection
- **Java** — extends/implements extraction, Spring Boot plugin
- **Kotlin** — heritage regex, version features
- **Ruby** — Rails plugin, version features
- **CSS** — version feature detection

#### Framework & integration plugins
- **Laravel** — Livewire v2/v3, Filament v3, Nova, Blade, Inertia, sub-plugins
- **Vue / Nuxt** — component graph, Inertia edge resolution
- **React / React Native** — platform-specific edges, Expo Router
- **Next.js / Express / NestJS / Fastify** — route & middleware extraction
- **tRPC / GraphQL / Socket.io** — API edge types
- **Prisma / TypeORM / Drizzle / Mongoose / Sequelize** — ORM-specific edges
- **Zustand / Redux** — state management tool
- **Zod** — schema validation edges
- **n8n** — workflow plugin (25 tests)
- **Testing frameworks** — edge types for test coverage analysis

#### Infrastructure
- **AI semantic search** — Ollama + OpenAI embedding providers, vector store
- **Security hardening** — input validation, security utils
- **Batch DB operations** — optimized SQLite writes
- **Monorepo support** — workspace detection, cross-package edges
- **External plugin system** — dynamic tool registration
- **Plugin reorganization** — versioned languages, categorized integrations

### Fixed

- Inertia edge resolution in integration tests
- Bootstrap routing path normalization
- ORM-specific edge type resolution in pipeline
- Kotlin heritage regex parsing
- Go/n8n/tRPC integration improvements
- Missing `handler`/`metadata` fields in `RouteRow` + null-check `file_id`
- n8n plugin test alignment with implementation
- Seed edge types fix, PageRank cache fix

### Changed

- Pipeline performance optimizations
- Deterministic watcher tests
- Search upgraded to async

[0.1.0]: https://github.com/nicovell3/trace-mcp/releases/tag/v0.1.0
