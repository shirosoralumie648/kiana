(() => {
  const root = document.documentElement;
  const system = matchMedia('(prefers-color-scheme: dark)');
  const options = ['system', 'light', 'dark'];
  const languages = ['zh-CN', 'en'];
  const get = key => { try { return localStorage.getItem(key); } catch { return null; } };
  const put = (key, value) => { try { localStorage.setItem(key, value); } catch {} };
  const apply = () => {
    const theme = get('kiana.console.theme');
    const lang = get('kiana.console.lang');
    root.dataset.themeChoice = options.includes(theme) ? theme : 'system';
    root.dataset.theme = root.dataset.themeChoice === 'system' ? (system.matches ? 'dark' : 'light') : theme;
    root.lang = languages.includes(lang) ? lang : (navigator.language.startsWith('zh') ? 'zh-CN' : 'en');
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', root.dataset.theme === 'dark' ? '#161b24' : '#f5f7fb');
    document.dispatchEvent(new Event('console-preferences'));
  };
  system.addEventListener('change', apply);
  document.addEventListener('console-set-preferences', event => {
    if (!(event instanceof CustomEvent)) return;
    for (const [key, values] of Object.entries({theme:options, lang:languages})) {
      if (values.includes(event.detail?.[key])) put('kiana.console.' + key, event.detail[key]);
    }
    apply();
  });
  apply();
})();
