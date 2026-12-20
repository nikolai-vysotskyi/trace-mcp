export const savings = {
  title: 'Économies d’usage',
  refresh: 'Actualiser',
  heroLabel: 'Moins de jetons d’entrée',
  heroValue: '−{{pct}}%',
  heroUsd:
    'Au moins {{tokens}} jetons rendus — environ {{usd}}, au tarif de référence Opus ({{model}}, {{rate}} par million de jetons d’entrée).',
  heroUsdDetected:
    'Au moins {{tokens}} jetons rendus — environ {{usd}}, calculé avec votre modèle configuré {{model}} ({{rate}} par million de jetons d’entrée).',
  heroUsdLegacy:
    'Au moins {{tokens}} jetons rendus — environ {{usd}}, au tarif {{model}} ({{rate}} par million de jetons d’entrée).',
  periodLabel: 'Période',
  period7d: '7D',
  period30d: '30D',
  period90d: '90D',
  periodAll: 'Tout',
  periodRange7d: '7 derniers jours',
  periodRange30d: '30 derniers jours',
  periodRange90d: '90 derniers jours',
  periodRangeAll: 'Depuis le début',
  sectionTrend: 'Jetons économisés par jour',
  chartWeekly: 'Regroupé par semaine',
  chartEmpty:
    'Les statistiques quotidiennes sont enregistrées à partir de maintenant — ce graphique se remplira au fur et à mesure de votre utilisation de trace-mcp.',
  dailySince: 'Suivi quotidien depuis le {{date}}',
  periodNotEnough: 'Pas encore assez d’appels mesurés sur cette période ({{calls}} sur {{min}}).',
  periodPartial:
    'L’enregistrement quotidien a commencé le {{date}} — {{calls}} appels mesurés enregistrés depuis. L’usage antérieur est inclus dans votre total historique ({{allCalls}} appels mesurés), sans détail par jour.',
  periodPartialFigure:
    'Fenêtre partielle : l’enregistrement quotidien a commencé le {{date}} — les jours avant cette date ne sont pas inclus.',
  sectionBreakdown: 'Comment c’est compté',
  rowBaseline: 'Référence : lecture de fichiers (estimée)',
  rowReturned: 'Jetons rendus (mesurés)',
  rowReduction: 'Réduction',
  rowCalls: 'Appels d’outils mesurés',
  rowPricedAt: 'Tarif',
  rowPeriod: 'Période',
  rowExcluded: 'Appels exclus, non mesurés',
  rowSince: 'Comptage depuis',
  unknown: 'Inconnu',
  sectionMethod: 'Méthode',
  methodBody:
    'La moitié rendue est une estimation (caractères/4) des jetons passés sur le fil. La moitié de référence — ce que les mêmes questions auraient coûté en lectures de fichiers — reste une estimation : ce chiffre est un plancher, pas un titre. Les montants en dollars utilisent le tarif d’entrée de référence Opus pour que les installations soient comparables ; votre facture réelle dépend de votre modèle.',
  methodLink: 'Lire la méthode',
  rowRedirect: 'Redirection PreToolUse',
  redirectOn: 'Activée',
  redirectOff: 'Coupée — ce chiffre est un plancher',
  redirectOffBody:
    'Le hook de redirection n’est pas installé : les agents lisent les fichiers directement et seuls les appels trace-mcp volontaires sont comptés. Activez la redirection dans Clients MCP pour boucler la boucle.',
  notEnoughTitle: 'Pas encore assez d\'appels mesurés',
  notEnoughSubtitle: 'Utilisez trace-mcp depuis votre agent un moment, puis revenez.',
};
