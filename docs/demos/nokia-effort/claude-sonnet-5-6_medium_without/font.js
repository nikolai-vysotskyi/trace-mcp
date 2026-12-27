// Шрифт 5×7. Каждый символ — 7 строк, строка — число 0..31 в base32 (старший бит слева).
(function (root) {
  const G = {
    A: 'ehhvhhh', B: 'uhhuhhu', C: 'ehggghe', D: 'uhhhhhu', E: 'vgguggv', F: 'vgguggg', G: 'ehgnhhf',
    H: 'hhhvhhh', I: 'e44444e', J: '72222ic', K: 'hikokih', L: 'ggggggv', M: 'hrllhhh', N: 'hhpljhh',
    O: 'ehhhhhe', P: 'uhhuggg', Q: 'ehhhlid', R: 'uhhukih', S: 'fgge11u', T: 'v444444', U: 'hhhhhhe',
    V: 'hhhhha4', W: 'hhhllla', X: 'hha4ahh', Y: 'hha4444', Z: 'v1248gv',
    'Б': 'vgguhhu', 'Г': 'vgggggg', 'Д': '6aaaavh', 'Ё': 'a0vgugv', 'Ж': 'lllelll', 'З': 'eh161he',
    'И': 'hhjlphh', 'Й': 'a4hjlph', 'Л': '799999p', 'П': 'vhhhhhh', 'У': 'hhhf11e', 'Ф': '4ellle4',
    'Ц': 'iiiiiv1', 'Ч': 'hhhf111', 'Ш': 'llllllv', 'Щ': 'lllllv1', 'Ъ': 'o88e99e', 'Ы': 'hhhpllp',
    'Ь': 'ggguhhu', 'Э': 'eh171he', 'Ю': 'illtlli', 'Я': 'fhhf59h',
    0: 'ehjlphe', 1: '4c4444e', 2: 'eh1248v', 3: 'v2421he', 4: '26aiv22', 5: 'vgu11he', 6: '68guhhe',
    7: 'v124888', 8: 'ehhehhe', 9: 'ehhf12c',
    ' ': '0000000', '.': '00000cc', ',': '0000c48', '!': '4444404', '?': 'eh12404', '-': '000v000',
    '+': '044v440', ':': '0cc0cc0', ';': '0cc0c48', "'": '4480000', '"': 'aa00000', '(': '2488842',
    ')': '8422248', '/': '01248g0', '@': 'eh1dlle', '#': 'aavavaa', '*': '04lel40', '=': '00v0v00',
    '_': '000000v', '%': 'op248j3', '&': 'cik8lid', '<': '248g842', '>': '8421248',
  };
  // Кириллические буквы, совпадающие по начертанию с латинскими.
  const same = { 'А': 'A', 'В': 'B', 'Е': 'E', 'К': 'K', 'М': 'M', 'Н': 'H', 'О': 'O', 'Р': 'P', 'С': 'C', 'Т': 'T', 'Х': 'X' };
  for (const [ru, en] of Object.entries(same)) G[ru] = G[en];
  if (typeof module !== 'undefined') module.exports = G;
  else root.FONT = G;
})(this);
