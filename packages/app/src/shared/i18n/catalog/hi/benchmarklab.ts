export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'ताज़ा करें',
  sectionSetup: 'सेटअप',
  projectLabel: 'प्रोजेक्ट',
  noProjects: 'अभी कोई प्रोजेक्ट नहीं — पहले Workspace में जोड़ें।',
  wrongProject:
    'यह बैटरी trace-mcp के अपने कोड (IndexingPipeline, gatherContext…) के बारे में पूछती है। trace-mcp प्रोजेक्ट चुनें — अन्य प्रोजेक्ट हर कोड प्रश्न चूक जाते हैं।',
  armsLabel: 'आर्म',
  batteryNote: '{{count}} फिक्सचर × {{arms}} आर्म',
  run: 'बेंचमार्क चलाएँ',
  running: 'चल रहा है…',
  runningNote: 'बैटरी स्थानीय इंडेक्स पर चलती है — आमतौर पर कुछ सेकंड।',
  runFailed: 'रन विफल रहा',
  sectionResults: 'परिणाम',
  sectionHistory: 'पिछले रन',
  noRunsTitle: 'अभी कोई रन नहीं',
  noRunsSubtitle: 'आर्म चुनें और बेंचमार्क चलाएँ — हर रन सहेजा जाता है।',
  tableFixture: 'फिक्सचर',
  tableArm: 'आर्म',
  tableTokens: 'टोकन',
  tableCalls: 'कॉल',
  tableSuccess: 'सफलता',
  tableSavings: 'फ़ाइल-पठन से',
  tableCost: 'लागत (USD)',
  controlNote: 'नियंत्रण',
  exportMarkdown: 'मार्कडाउन निर्यात करें',
  copyMarkdown: 'कॉपी करें',
  copied: 'कॉपी हुआ',
  provenance: '{{date}} को मापा गया · बिल्ड {{build}} · बैटरी {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} ने {{fixtures}} में से {{success}} प्रश्नों के उत्तर दिए (फ़ाइल पढ़ना: {{control}})। दोनों द्वारा उत्तर दिए गए {{comparable}} प्रश्नों पर, {{arm}} ने फ़ाइल-पठन टोकन का {{pct}} खर्च किया।',
  verdictNone:
    '{{arm}} ने {{fixtures}} में से {{success}} प्रश्नों के उत्तर दिए (फ़ाइल पढ़ना: {{control}})। कोई भी प्रश्न दोनों ने उत्तर नहीं दिया, इसलिए टोकन लागत तुलनीय नहीं है।',
  verdictNoControl:
    '{{arm}} ने {{fixtures}} में से {{success}} प्रश्नों के उत्तर दिए। कोई फ़ाइल-पठन नियंत्रण नहीं चलाया गया, इसलिए टोकन लागत तुलनीय नहीं है।',
  allCodeMissed:
    'प्रत्येक कोड प्रश्न ({{count}}) हर कॉन्फ़िगरेशन ने चूक गया — यह बैटरी trace-mcp के अपने कोड के बारे में पूछती है। इसे trace-mcp प्रोजेक्ट पर चलाएँ।',
  fixtureLegend:
    'वापस किए गए टोकन · ✓ अपेक्षित उत्तर मिला · ✗ चूक गया — कारण संख्या के नीचे है।',
  sectionMethod: 'विधि',
  methodBody:
    'हर संख्या मापी हुई है: उसी स्थिर बैटरी पर सटीक टोकन (o200k_base)। फ़ाइल-पठन बिना इंडेक्स वाला नियंत्रण है; v1 बाहरी सर्वर नहीं मापता।',
};
