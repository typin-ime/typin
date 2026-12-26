// 小麥注音（McBopomofoWeb）：直接操作它公開的 InputController，設定和它的 Windows 版預設相同。
// 用法：node mcbopomofo.js <編譯好的 McBopomofoWeb 資料夾> typing.tsv > mcbopomofo.tsv
const fs = require("fs");
const path = require("path");

const root = path.resolve(process.argv[2]);
const { InputController } = require(path.join(root, "dist/src/index.js"));
const { Key, KeyName } = require(path.join(root, "dist/src/McBopomofo/Key.js"));

let sent = "";
const controller = new InputController({
  reset() {},
  update() {},
  commitString(text) {
    sent += text;
  },
});
controller.setTraditionalMode(false);
controller.setKeyboardLayout("standard");
controller.setSelectPhrase("before_cursor");

function type(keys) {
  sent = "";
  for (const key of keys) {
    controller.mcbopomofoKeyEvent(key === " " ? new Key(" ", KeyName.SPACE) : Key.asciiKey(key));
  }
  controller.mcbopomofoKeyEvent(Key.namedKey(KeyName.RETURN));
  return sent;
}

for (const line of fs.readFileSync(process.argv[3], "utf8").split("\n")) {
  if (!line) continue;
  const [id, mode, before, keys] = line.split("\t");
  controller.reset();
  const first = mode === "after" ? type(before) : "";
  console.log([id, mode, first, type(keys)].join("\t"));
}
