import { webkit } from '@playwright/test';
const b = await webkit.launch();
const p = await b.newPage({ viewport: { width: 1600, height: 900 } });
await p.goto('http://127.0.0.1:5181/');
await p.evaluate(() => localStorage.setItem('zealot:right-panel-w', '330'));
await p.request.post('http://127.0.0.1:5181/api/auth/login', { data: { username: 'desktop', password: 'DesktopDemo288!' } });
await p.goto('http://127.0.0.1:5181/item/Z-E5%20Desktop%20Native%20Support');
await p.waitForSelector('right-sidebar .item-card');
await p.waitForTimeout(800);
console.log(await p.evaluate(() => {
  const sb = document.querySelector('right-sidebar').getBoundingClientRect();
  const over = [...document.querySelectorAll('right-sidebar *')].filter(el => { const r = el.getBoundingClientRect(); return r.right > sb.right + 1 && r.width > 0; });
  return `sidebar right ${Math.round(sb.right)}; over: ` + over.slice(0, 8).map(el => `${el.tagName.toLowerCase()}.${[...el.classList].join('.')}@${Math.round(el.getBoundingClientRect().right)}`).join(', ');
}));
await p.screenshot({ path: process.argv[2], clip: { x: 1000, y: 0, width: 600, height: 900 } });
await b.close();
