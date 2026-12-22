const $ = selector => document.querySelector(selector);
const command = $('#cmd'), report = $('#report'), copy = $('#copy');
const online = command.textContent, hint = $('#hint').textContent;
let offline = false;
function render() {
  report.closest('label').hidden = offline;
  $('#hint').textContent = offline ? '下载离线包和 SHA256SUMS，传到节点的同一空目录。在该目录以 root 校验并安装。' : hint;
  command.textContent = offline
    ? "grep '  pvesail-offline.tar.gz$' SHA256SUMS | sha256sum -c - && tar -xzf pvesail-offline.tar.gz && bash install.sh --offline"
    : online + (report.checked ? ' --report' : '');
  copy.textContent = '复制命令';
}
document.querySelectorAll('[data-kind]').forEach(button => button.onclick = () => {
  document.querySelectorAll('[data-kind]').forEach(item => item.setAttribute('aria-pressed', item === button));
  offline = button.dataset.kind === 'offline';
  render();
});
report.onchange = render;
copy.onclick = async () => {
  try {
    await navigator.clipboard.writeText(command.textContent);
    copy.textContent = '已复制 ✓';
  } catch {
    const range = document.createRange();
    range.selectNodeContents(command);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    copy.textContent = '请手动复制';
  }
  setTimeout(() => copy.textContent = '复制命令', 2300);
};
if (location.hash === '#privacy') $('#privacy').open = true;
report.checked = false;
render();
