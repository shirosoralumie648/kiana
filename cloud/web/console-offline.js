'use strict';
// Public fallback only. Never store account payloads in Cache Storage.
const version = 'console-offline-v1';
self.addEventListener('install',event => {
  event.waitUntil(caches.open(version).then(cache => cache.add('/offline.html')));
});
self.addEventListener('activate',event => {
  event.waitUntil(caches.keys().then(keys => Promise.all(keys
    .filter(key => key.startsWith('console-offline-') && key !== version)
    .map(key => caches.delete(key)))).then(() => self.clients.claim()));
});
self.addEventListener('fetch',event => {
  const url = new URL(event.request.url);
  const pages = ['/', '/welcome', '/overview', '/pm', '/usage', '/requests',
    '/devices', '/backups', '/settings', '/setup', '/pair'];
  if (event.request.mode !== 'navigate' || url.origin !== self.location.origin || !pages.includes(url.pathname)) return;
  event.respondWith(fetch(event.request).catch(async () => (await caches.match('/offline.html')) ?? Response.error()));
});
