export const benchmarklab = {
  title: 'बेंचमार्क',
  refresh: 'ताज़ा करें',
  sectionSetup: 'सेटअप',
  projectLabel: 'प्रोजेक्ट',
  noProjects: 'अभी कोई प्रोजेक्ट नहीं — पहले डैशबोर्ड में जोड़ें।',
  wrongProject:
    'यह बैटरी trace-mcp के अपने कोड (IndexingPipeline, gatherContext…) के बारे में पूछती है। trace-mcp प्रोजेक्ट चुनें — अन्य प्रोजेक्ट हर कोड प्रश्न चूक जाते हैं।',
  armsLabel: 'मोड',
  batteryNote: '{{count}} प्रश्न × {{arms}} मोड',
  run: 'बेंचमार्क चलाएँ',
  running: 'चल रहा है…',
  runningNote: 'बैटरी स्थानीय इंडेक्स पर चलती है — आमतौर पर कुछ सेकंड।',
  runFailed: 'रन विफल रहा',
  sectionResults: 'परिणाम',
  sectionHistory: 'पिछले रन',
  noRunsTitle: 'अभी कोई रन नहीं',
  noRunsSubtitle: 'मोड चुनें और बेंचमार्क चलाएँ — हर रन सहेजा जाता है।',
  tableFixture: 'प्रश्न',
  tableArm: 'मोड',
  tableTokens: 'वापस किए गए टोकन',
  tableCalls: 'टूल कॉल',
  tableSuccess: 'उत्तर दिए गए प्रश्न',
  tableSavings: 'बेसलाइन की तुलना में टोकन बचत',
  tableCost: 'लागत (USD)',
  controlNote: 'बेसलाइन',
  armFileReading: 'फ़ाइल पढ़ना — trace‑mcp नहीं (बेसलाइन)',
  armMinimal: 'minimal प्रीसेट',
  armStandard: 'standard प्रीसेट',
  armFileReadingDesc: 'डिस्क से कच्ची फ़ाइल रीड, बिना इंडेक्स — उन्हीं प्रश्नों की लागत बिना trace-mcp के।',
  armMinimalDesc: 'वितरित प्रीसेट: खोज, आउटलाइन, एकल प्रतीक रीड।',
  armStandardDesc: 'वितरित प्रीसेट: पैक किए गए संदर्भ लिफ़ाफ़े और शीर्ष हिट का प्रतीक स्रोत।',
  fixturesCount: '{{count}} फिक्सचर',
  tableNote:
    'टूल कॉल: trace-mcp कॉल (बेसलाइन के लिए फ़ाइल रीड)। उत्तर दिए गए: अपेक्षित उत्तर मिला।',
  savingsSaved: '{{pct}} बचत',
  savingsMore: '{{pct}} अधिक',
  exportMarkdown: 'मार्कडाउन निर्यात करें',
  copyMarkdown: 'कॉपी करें',
  copied: 'कॉपी हुआ',
  provenance: '{{date}} को मापा गया · बिल्ड {{build}}',
  verdictPaired:
    '{{arm}} — {{success}}/{{fixtures}} उत्तर दिए गए · बेसलाइन की तुलना में {{savings}} (साझा प्रश्न: {{comparable}})',
  verdictNone:
    '{{arm}} — {{success}}/{{fixtures}} उत्तर दिए गए · बेसलाइन के साथ कोई साझा प्रश्न नहीं, इसलिए टोकन लागत तुलनीय नहीं है।',
  verdictNoControl:
    '{{arm}} — {{success}}/{{fixtures}} उत्तर दिए गए · कोई बेसलाइन (फ़ाइल पढ़ना, trace-mcp नहीं) नहीं चलाया गया, इसलिए टोकन लागत तुलनीय नहीं है।',
  allCodeMissed:
    'किसी भी मोड ने {{count}} कोड प्रश्नों में से किसी का उत्तर नहीं दिया — यह बैटरी trace-mcp के अपने कोड के बारे में पूछती है। इसे trace-mcp प्रोजेक्ट पर चलाएँ।',
  fixtureLegend:
    'प्रत्येक सेल: वापस किए गए टोकन, फिर ✓ यदि अपेक्षित उत्तर मिला, ✗ यदि नहीं। कारण, यदि है, तो सेल के नीचे दिखाया जाता है।',
  fixtureKinds:
    'प्रकार: symbol = खोजने के लिए कोड प्रतीक · file = शामिल करने के लिए फ़ाइल · decision = पुनः प्राप्त करने के लिए दर्ज निर्णय।',
  kindSymbol: 'कोड प्रतीक',
  kindFile: 'फ़ाइल',
  kindDecision: 'दर्ज निर्णय',
  sectionMethod: 'विधि',
  methodBody:
    'हर संख्या मापी हुई है: उसी स्थिर बैटरी पर सटीक टोकन (o200k_base)। बेसलाइन = बिना trace-mcp और बिना इंडेक्स के फ़ाइल पढ़ना; प्रीसेट वितरित trace-mcp टूल मापते हैं। v1 बाहरी सर्वर नहीं मापता।',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: 'यह बैटरी trace-mcp को उसके ही कोडबेस पर मापती है — इसके सवाल trace-mcp की फ़ाइलों और प्रतीकों के बारे में हैं, आपके प्रोजेक्ट के बारे में नहीं।',
  publishedResults: 'प्रकाशित परिणाम देखें',
};
