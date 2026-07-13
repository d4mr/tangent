// Visible proof that the content script ran: a fixed banner at the top.
const b = document.createElement('div');
b.textContent = '✅ Tangent extension content script is running';
b.style.cssText = 'position:fixed;top:0;left:0;right:0;z-index:2147483647;background:#6d28d9;color:#fff;font:600 14px system-ui;padding:8px 12px;text-align:center;';
document.documentElement.appendChild(b);
