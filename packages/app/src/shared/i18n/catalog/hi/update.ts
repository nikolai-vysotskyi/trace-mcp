export const update = {
  staleRoots: 'MCP क्लाइंट अब भी v{{version}} चला रहे हैं',
  staleRootsTitle:
    'आपके एडिटर trace-mcp को {{pkgDir}} से चलाते हैं, जहाँ v{{version}} है। वह कॉपी किसी दूसरे npm से इंस्टॉल हुई थी, इसलिए इस ऐप के अपडेट से उसमें कुछ नहीं बदला — जब तक वह अपडेट नहीं होती, हर MCP क्लाइंट पुराना सर्वर ही इस्तेमाल करता रहेगा।\n\nटर्मिनल से अपडेट करें:\n{{command}}',
  copyStaleRootCommand: 'अपडेट कमांड कॉपी करें',

  duplicateApps: 'एक से अधिक बार इंस्टॉल है',
  duplicateApp: '{{path}} · v{{version}}',
  duplicateAppRunning: '{{path}} · v{{version}} — अभी चल रही है',
  duplicateAppsTitle:
    'इस Mac पर trace-mcp की एक से अधिक प्रतियाँ हैं:\n\n{{list}}\n\nकेवल वही प्रति अपडेट होती है जिसे आप खोलते हैं, इसलिए अगली बार आप जो शुरू करेंगे वही आपका संस्करण तय करेगी। जिस प्रति का उपयोग करते हैं उसे रखें और दूसरी को ट्रैश में डालें — या दूसरी को एक बार खोलकर उसे स्वयं अपडेट होने दें।',
  revealDuplicateApp: 'दूसरी प्रति Finder में दिखाएँ',

  headerVersion: 'वर्ज़न {{version}}',
  headerChecking: 'जाँच हो रही है…',
  headerAvailable: 'वर्ज़न {{version}} उपलब्ध',
  headerUpToDate: 'अप टू डेट · {{when}} जाँचा गया',
  headerDaemonAvailable: 'डेमॉन अपडेट उपलब्ध · v{{version}}',
  headerBothAvailable: 'ऐप और डेमॉन दोनों के अपडेट उपलब्ध',

  cardReadyTitle: 'v{{version}} तैयार',
  cardReadySubtitle: 'इंस्टॉल के लिए रीस्टार्ट करें · v{{current}}',
  cardRestart: 'trace-mcp ऐप फिर से शुरू करें',
  cardAvailableTitle: 'v{{version}} उपलब्ध',
  cardAvailableSubtitle: 'अभी v{{current}} · {{when}} जाँचा गया',
  cardUpdate: 'अपडेट',
  cardUpdating: 'अपडेट हो रहा है…',

  settingsTitle: 'अपडेट',
  settingsAppRow: 'ऐप',
  settingsDaemonRow: 'डेमॉन',
  settingsCheck: 'अपडेट देखें',
  channelNotConfigured: 'अपडेट चैनल कॉन्फ़िगर नहीं है',
  errorChannelNotConfigured: 'अपडेट चैनल कॉन्फ़िगर नहीं है — अपडेट करने के लिए ऐप को फिर से इंस्टॉल करें।',
  // ── Errors built in the main process ───────────────────────────────
  updateFailed: 'अपडेट विफल रहा',
  errorRateLimited: 'दर सीमा लगी ({{seconds}} सेकंड)',
  errorGitHubRateLimit: 'GitHub दर सीमा लगी',
  errorHttp: 'HTTP {{status}}',
  errorNoReleaseTag: 'कोई रिलीज़ टैग नहीं',
  errorOffline: 'ऑफ़लाइन',
  errorUnknown: 'अज्ञात त्रुटि',
  errorFullLog: 'पूरा लॉग: {{path}}',
  errorNoNpm: '`npm` नहीं मिला। Node/npm इंस्टॉल करें या उसे अपनी लॉगिन शेल PATH में जोड़ें।',
  errorNoNpmLooked: '`npm` नहीं मिला। इनमें खोजा गया: SHELL प्रोफ़ाइल, /opt/homebrew, /usr/local, nvm, Herd। Node/npm इंस्टॉल करें या उसे अपनी लॉगिन शेल PATH में जोड़ें।',
  errorDaemonNotNpm: 'चल रहा डेमन npm इंस्टॉल नहीं है — यह ऐप उसे अपने आप अपडेट नहीं कर सकता।',
  errorInstalledRestartFailed: 'v{{version}} इंस्टॉल हुआ, लेकिन डेमन फिर चालू करने में विफल रहा: {{error}}। अपडेट लागू करने के लिए trace-mcp डेमन फिर से शुरू करें।',
  versionLatest: 'नवीनतम',

} as const;
