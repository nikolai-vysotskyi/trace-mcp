# WP-F4 fixture — framework + advanced tool families

Source fixture for `crates/trace-mcp/tests/f4_contract.rs` and the
`rust/fixtures/contracts/f4_*.json` snapshots.

## Covered (implemented against the main index DB)

- Framework: `get_component_tree`, `get_request_flow`, `get_middleware_chain`,
  `get_module_graph`, `get_di_tree`, `get_navigation_graph`,
  `get_screen_context`, `get_model_context`, `get_schema`, `get_event_graph`,
  `find_usages`, `get_call_graph`, `get_tests_for`, `get_livewire_context`,
  `get_nova_resource`, `get_state_stores`.
- Advanced graph/search: `graph_query`, `traverse_graph`, `get_dataflow`,
  `snapshot_graph`, `list_graph_snapshots`, `diff_graph_snapshots`,
  `export_graph`, `visualize_graph` (file granularity), `get_dependency_diagram`,
  `search_text`.
- Intent/domains: `query_by_intent`, `get_domain_map`, `get_domain_context`,
  `get_cross_domain_deps` (heuristic path/name domain builder ported).
- Workspaces: `get_workspace_map`, `get_cross_workspace_impact`.
- Ops: `discover_claude_sessions` (add_as_subprojects requires the topology
  store and returns `unsupported`), `get_health_trends`.

Framework metadata tools read the v37 tables (`components`, `routes`,
`migrations`, `orm_models`, `orm_associations`, `rn_screens`) and return
`not_found` when the requested framework entity is not indexed. Tests seed
those tables explicitly because the current Rust indexer does not populate
framework metadata yet.

## Deferred (registered with exact schemas; clear `unsupported` errors)

- Multi-repo topology/subproject family (15 tools: `get_service_map`,
  `get_cross_service_impact`, `get_api_contract`, `get_service_deps`,
  `get_contract_drift`, `get_federation_impact`, `get_subproject_graph`,
  `get_subproject_impact`, `subproject_add_repo`, `subproject_sync`,
  `detect_topic_tunnels`, `get_subproject_clients`, `get_contract_versions`,
  `visualize_subproject_topology`, `discover_claude_sessions`
  `add_as_subprojects=true`).
- Runtime intelligence / OTLP (4 tools: `get_runtime_profile`,
  `get_runtime_call_graph`, `get_endpoint_analytics`, `get_runtime_deps`).
- Hermes session discovery (`discover_hermes_sessions`).
- Git-backed predictive intelligence (`predict_bugs`, `detect_drift`,
  `get_tech_debt`, `assess_change_risk`, `get_file_health_timeline`,
  `get_graph_timeline`).

All 59 tools are listed in `tools/list` with TS-identical names, descriptions
and input schemas (`f4_tools_list.json`).
