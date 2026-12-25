import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { parse as parseJsonc } from 'jsonc-parser';
import type { DetectedMcpClient } from './mcp-detector-types';
import {
  MCP_CLIENT_SPECS,
  type McpClientFormat,
  type McpClientName,
  resolveMcpClientPath,
} from './mcp-detector-registry';
import { listOrchestratorConnectors, resolveOrchestratorCli } from './orchestrator';

export * from './mcp-detector-types';

function readIfExists(filePath: string): string | null {
  try {
    return fs.readFileSync(filePath, 'utf-8');
  } catch {
    return null;
  }
}

/** Either server key counts as configured (`trace-mcp` is the pre-TRA-611 name). */
function hasServerKey(map: unknown): boolean {
  if (!map || typeof map !== 'object') return false;
  const m = map as Record<string, unknown>;
  return 'trace' in m || 'trace-mcp' in m;
}

function parseJson(raw: string): Record<string, unknown> | null {
  try {
    return parseJsonc(raw) as Record<string, unknown> | null;
  } catch {
    return null;
  }
}

const CODEX_TOML_HEADER = /^\[mcp_servers\s*\.\s*["']?trace(?:-mcp)?["']?\s*(?:\.[^\]]*)?\]/m;

/** `[[mcp_servers]]` array-of-tables (Mistral Vibe): any block whose `name` is trace. */
function vibeHasTrace(content: string): boolean {
  let inBlock = false;
  for (const rawLine of content.split('\n')) {
    const line = rawLine.trim();
    if (/^\[\[\s*mcp_servers\s*\]\]$/.test(line)) {
      inBlock = true;
      continue;
    }
    if (inBlock && line.startsWith('[')) {
      // A sub-table (`[mcp_servers.auth]`) belongs to the current block; a
      // fresh array element or unrelated table ends it.
      if (!/^\[\s*mcp_servers\./.test(line)) inBlock = false;
      continue;
    }
    if (!inBlock) continue;
    if (/^name\s*=\s*["']trace(?:-mcp)?["']/.test(line)) return true;
  }
  return false;
}

function probeTraceEntry(format: McpClientFormat, raw: string): boolean {
  switch (format) {
    case 'amp-jsonc': {
      const parsed = parseJson(raw);
      return hasServerKey(parsed?.['amp.mcpServers']);
    }
    case 'zed-jsonc': {
      const parsed = parseJson(raw);
      return hasServerKey(parsed?.context_servers);
    }
    case 'opencode-json':
    case 'crush-json': {
      const parsed = parseJson(raw);
      const mcp = parsed?.mcp as Record<string, unknown> | undefined;
      if (hasServerKey(mcp)) return true;
      return hasServerKey(mcp?.servers);
    }
    case 'codex-toml':
      return CODEX_TOML_HEADER.test(raw);
    case 'vibe-toml':
      return vibeHasTrace(raw);
    case 'hermes-yaml':
      return /^mcp_servers\s*:\s*$[\s\S]*?^\s+trace(?:-mcp)?\s*:/m.test(raw);
    case 'goose-yaml':
      return /^extensions\s*:\s*$[\s\S]*?^\s+trace(?:-mcp)?\s*:/m.test(raw);
    case 'codewhale-json': {
      const parsed = parseJson(raw);
      return hasServerKey(parsed?.servers) || hasServerKey(parsed?.mcpServers);
    }
    case 'autohand-json': {
      const parsed = parseJson(raw);
      const mcp = parsed?.mcp as Record<string, unknown> | undefined;
      const servers = mcp?.servers;
      return (
        Array.isArray(servers) &&
        servers.some((entry) => {
          if (!entry || typeof entry !== 'object' || Array.isArray(entry)) return false;
          const name = (entry as Record<string, unknown>).name;
          return name === 'trace' || name === 'trace-mcp';
        })
      );
    }
    case 'muse-json': {
      const parsed = parseJson(raw);
      return hasServerKey(parsed?.mcpServers) || hasServerKey(parsed?.mcp_servers);
    }
    case 'mcp-servers':
    case 'factory-json':
    default: {
      const parsed = parseJson(raw);
      return hasServerKey(parsed?.mcpServers);
    }
  }
}

/** True when the workspace is a JetBrains IDE config dir with an mcpServer.xml. */
function detectJetbrains(home: string, platform: string): string | null {
  const jbConfigBase =
    platform === 'darwin'
      ? path.join(home, 'Library', 'Application Support', 'JetBrains')
      : platform === 'win32'
        ? path.join(process.env.APPDATA ?? path.join(home, 'AppData', 'Roaming'), 'JetBrains')
        : path.join(home, '.config', 'JetBrains');
  if (!fs.existsSync(jbConfigBase)) return null;
  try {
    for (const dir of fs.readdirSync(jbConfigBase)) {
      const mcpXml = path.join(jbConfigBase, dir, 'options', 'mcpServer.xml');
      if (fs.existsSync(mcpXml)) return mcpXml;
    }
  } catch {
    /* can't read dir */
  }
  return null;
}

/**
 * Single source of truth for detecting installed MCP clients and their configurations.
 * Reused across the CLI init command and Electron desktop app.
 */
export function detectMcpClients(projectRoot?: string, customHome?: string): DetectedMcpClient[] {
  const HOME =
    customHome?.trim() || process.env.HOME?.trim() || process.env.USERPROFILE?.trim() || os.homedir();
  const platform = os.platform();
  const clients: DetectedMcpClient[] = [];
  const ctx = {
    home: HOME,
    projectRoot,
    platform,
    env: process.env,
    exists: (p: string) => fs.existsSync(p),
    join: path.join,
  };

  const pushFile = (name: McpClientName, configPath: string, format: McpClientFormat): void => {
    const raw = readIfExists(configPath);
    if (raw === null) return;
    let hasTraceMcp = false;
    try {
      hasTraceMcp = probeTraceEntry(format, raw);
    } catch {
      hasTraceMcp = false;
    }
    clients.push({ name, configPath, hasTraceMcp });
  };

  // Claude Code and Claw Code read both a project file and a global file (and
  // Claude Code also accepts mcpServers in ~/.claude/settings.json) — report
  // every file that exists, project first, matching their own search order.
  if (projectRoot) {
    pushFile('claude-code', path.join(projectRoot, '.mcp.json'), 'mcp-servers');
  }
  pushFile('claude-code', path.join(HOME, '.claude.json'), 'mcp-servers');
  pushFile('claude-code', path.join(HOME, '.claude', 'settings.json'), 'mcp-servers');

  if (projectRoot) {
    pushFile('claw-code', path.join(projectRoot, '.claw.json'), 'mcp-servers');
  }
  pushFile('claw-code', path.join(HOME, '.claw', 'settings.json'), 'mcp-servers');

  for (const spec of MCP_CLIENT_SPECS) {
    if (spec.name === 'claude-code' || spec.name === 'claw-code') continue;
    // Manual clients have no file to probe; JetBrains / Warp / Orchestrator
    // have their own presence checks below.
    if (spec.format === 'manual' || spec.format === 'orchestrator') continue;
    if (spec.name === 'jetbrains-ai' || spec.name === 'warp') continue;

    const globalPath = resolveMcpClientPath(spec.name, 'global', ctx);
    if (globalPath && fs.existsSync(globalPath)) {
      pushFile(spec.name, globalPath, spec.format);
      continue;
    }
    if (projectRoot && !spec.alwaysGlobal && spec.projectPath) {
      const projPath = spec.projectPath(ctx);
      if (projPath && fs.existsSync(projPath)) {
        pushFile(spec.name, projPath, spec.format);
      }
    }
  }

  // JetBrains AI Assistant: detect via IDE mcpServer.xml in JetBrains config dirs
  {
    const mcpXml = detectJetbrains(HOME, platform);
    if (mcpXml) {
      clients.push({ name: 'jetbrains-ai', configPath: mcpXml, hasTraceMcp: false });
    }
  }

  // Warp: detection via app presence
  {
    const warpPaths =
      platform === 'darwin'
        ? ['/Applications/Warp.app', path.join(HOME, 'Applications', 'Warp.app')]
        : platform === 'win32'
          ? [
              path.join(
                process.env.LOCALAPPDATA ?? path.join(HOME, 'AppData', 'Local'),
                'Programs',
                'Warp',
              ),
            ]
          : [path.join(HOME, '.local', 'share', 'warp-terminal'), '/usr/bin/warp-terminal'];
    const installed = warpPaths.some((p) => {
      try {
        return fs.existsSync(p);
      } catch {
        return false;
      }
    });
    if (installed) {
      clients.push({
        name: 'warp',
        configPath: '<Warp Settings → Agents → MCP servers>',
        hasTraceMcp: false,
      });
    }
  }

  // Orchestrator (Orchestrator.inc / AO): detected by its `ao` CLI, not a
  // project file. Connectors are daemon-managed (`ao connector`), so the
  // configured check reads the connector list through the resolved binary.
  {
    const aoCli = resolveOrchestratorCli(HOME, process.env, platform);
    if (aoCli) {
      const listing = listOrchestratorConnectors(aoCli);
      const hasTraceMcp =
        listing.ok &&
        listing.connectors.some((c) => c.key === 'trace' || c.key === 'trace-mcp');
      clients.push({ name: 'orchestrator', configPath: aoCli, hasTraceMcp });
    }
  }

  return clients;
}
