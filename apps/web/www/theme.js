// Mismo tema que la consola (/app): comparten la preferencia guardada en este origen.
try {
  if (localStorage.getItem('agentdesk-theme') === 'light') document.documentElement.dataset.theme = 'light';
} catch (e) { /* sin almacenamiento */ }
