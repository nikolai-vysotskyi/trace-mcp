export const savings = {
  title: 'Nutzungseinsparungen',
  refresh: 'Aktualisieren',
  heroLabel: 'Weniger Eingabe-Tokens',
  heroValue: '−{{pct}}%',
  heroUsd:
    'Mindestens {{tokens}} Tokens zurückgegeben — etwa {{usd}}, zum Opus-Referenztarif ({{model}}, {{rate}} pro Million Eingabe-Tokens).',
  heroUsdDetected:
    'Mindestens {{tokens}} Tokens zurückgegeben — etwa {{usd}}, berechnet mit Ihrem konfigurierten Modell {{model}} ({{rate}} pro Million Eingabe-Tokens).',
  heroUsdLegacy:
    'Mindestens {{tokens}} Tokens zurückgegeben — etwa {{usd}}, berechnet mit {{model}} ({{rate}} pro Million Eingabe-Tokens).',
  periodLabel: 'Zeitraum',
  period7d: '7D',
  period30d: '30D',
  period90d: '90D',
  periodAll: 'Gesamt',
  periodRange7d: 'Letzte 7 Tage',
  periodRange30d: 'Letzte 30 Tage',
  periodRange90d: 'Letzte 90 Tage',
  periodRangeAll: 'Gesamte Zeit',
  sectionTrend: 'Gesparte Tokens pro Tag',
  chartWeekly: 'Nach Wochen gruppiert',
  chartEmpty:
    'Tagesstatistiken werden ab jetzt aufgezeichnet — dieses Diagramm füllt sich, während du trace-mcp nutzt.',
  dailySince: 'Tägliche Erfassung seit {{date}}',
  periodNotEnough: 'In diesem Zeitraum noch zu wenige gemessene Aufrufe ({{calls}} von {{min}}).',
  periodPartial:
    'Die Tageserfassung begann am {{date}} — seither wurden {{calls}} gemessene Aufrufe aufgezeichnet. Frühere Nutzung steckt in Ihrer Gesamtzahl ({{allCalls}} gemessene Aufrufe), ist aber nicht nach Tagen aufgeschlüsselt.',
  periodPartialFigure:
    'Teilfenster: Die Tageserfassung begann am {{date}} — frühere Tage sind nicht enthalten.',
  sectionBreakdown: 'So wurde gezählt',
  rowBaseline: 'Basis: Dateien lesen (geschätzt)',
  rowReturned: 'Zurückgegebene Tokens (gemessen)',
  rowReduction: 'Reduktion',
  rowCalls: 'Gemessene Tool-Aufrufe',
  rowPricedAt: 'Bewertet mit',
  rowPeriod: 'Zeitraum',
  rowExcluded: 'Als ungemessen ausgeschlossen',
  rowSince: 'Gezählt seit',
  unknown: 'Unbekannt',
  sectionMethod: 'Methode',
  methodBody:
    'Die zurückgegebene Hälfte ist eine Schätzung (Zeichen/4) der Tokens, die über die Leitung gingen. Die Basis-Hälfte — was dieselben Fragen als Dateilesen gekostet hätten — ist weiterhin eine Schätzung. Diese Zahl ist also eine Untergrenze, keine Schlagzeile. Die Dollarbeträge nutzen den Opus-Referenztarif für Eingaben, damit Installationen vergleichbar sind; Ihre tatsächliche Rechnung hängt von Ihrem Modell ab.',
  methodLink: 'Methode lesen',
  rowRedirect: 'PreToolUse-Redirect',
  redirectOn: 'An',
  redirectOff: 'Aus — diese Zahl ist eine Untergrenze',
  redirectOffBody:
    'Der Redirect-Hook ist nicht installiert: Agenten lesen Dateien weiter direkt, gezählt werden nur freiwillige trace-mcp-Aufrufe. Schalte den Redirect unter MCP-Clients ein, um die Schleife zu schließen.',
  notEnoughTitle: 'Noch zu wenige gemessene Aufrufe',
  notEnoughSubtitle: 'Nutze trace-mcp eine Weile aus deinem Agenten und schau später wieder vorbei.',
};
