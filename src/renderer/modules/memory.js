(() => {
  const section = document.getElementById('settings-section-memory');
  if (!section || !window.electronAPI?.getMemoryUsage) return;
  const $ = (id) => document.getElementById(id);
  const parts = ['app', 'page', 'network', 'other'];
  const history = [];
  const POINTS = 60;
  const size = (bytes) => (bytes >= 1024 ** 3 ? `${(bytes / 1024 ** 3).toFixed(1)} GB` : `${(bytes / 1024 ** 2).toFixed(bytes < 10 * 1024 ** 2 ? 1 : 0)} MB`);

  const drawGraph = () => {
    const peak = Math.max(...history);
    const top = peak * 1.2 || 1;
    const points = history.map((value, i) => `${((POINTS - history.length + i) * 600 / (POINTS - 1)).toFixed(1)} ${(120 - value / top * 120).toFixed(1)}`);
    const line = `M${points.join('L')}`;
    $('ram-graph-line').setAttribute('d', line);
    $('ram-graph-fill').setAttribute('d', `${line}L600 120L${points[0].split(' ')[0]} 120Z`);
    $('ram-peak').textContent = `Peak ${size(peak)}`;
  };

  const showCache = () => {
    const songs = Array.from(ramPrefetchCache.values()).filter((entry) => entry.bytes > 0).length;
    $('ram-cache').textContent = songs ? `${size(ramPrefetchBytes)}, ${songs} ${songs === 1 ? 'song' : 'songs'}` : 'None';
  };

  const visible = () => !document.hidden && section.getClientRects().length > 0;

  const refresh = async () => {
    if (!visible()) return;
    const now = await window.electronAPI.getMemoryUsage();
    history.push(now.total);
    if (history.length > POINTS) history.shift();
    $('ram-total').textContent = size(now.total);
    for (const part of parts) {
      const bar = section.querySelector(`[data-ram="${part}"]`);
      bar.style.setProperty('flex', `${now[part]} 1 0px`, 'important');
      bar.style.display = now[part] ? '' : 'none';
      const value = section.querySelector(`[data-ram-value="${part}"]`);
      value.textContent = size(now[part]);
      value.parentElement.style.setProperty('display', now[part] ? 'inline-flex' : 'none', 'important');
    }
    $('ram-system').textContent = `${size(now.systemUsed)} of ${size(now.systemTotal)} in use by all programs`;
    showCache();
    drawGraph();
  };

  let running = false;
  setInterval(() => {
    if (running) return;
    running = true;
    refresh().catch(() => {}).finally(() => { running = false; });
  }, 1000);

  $('btn-clear-ram').addEventListener('click', () => {
    clearRamPrefetchCache();
    window.electronAPI.clearWebFrameCache();
    showCache();
    showToast('RAM cache cleared', 'success');
  });
})();
