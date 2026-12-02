(() => {
    if (matchMedia('(pointer: coarse)').matches) return;
    const listeners = new AbortController();
    const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
    let buffer = '';
    let count = 0;
    let pending = false;
    let initialized = false;
    let stopped = false;
    const tabs = window.BroadcastChannel ? new BroadcastChannel('shahbibek-auth') : null;
    const feedback = (type, detail) => window.dispatchEvent(new CustomEvent('bibek:' + type, { detail }));
    function reset() {
        buffer = '';
        count = 0;
        feedback('progress', 0);
    }
    function finish(state, announce = true) {
        if (stopped) return;
        if (announce) tabs?.postMessage(state);
        stopped = true;
        listeners.abort();
        tabs?.close();
        reset();
        if (state === 'authenticated') {
            document.body.dataset.page = 'authenticated';
            feedback('authenticated');
            setTimeout(() => location.replace('/dashboard/'), reducedMotion.matches ? 0 : 550);
        } else {
            feedback('incorrect');
            setTimeout(() => {
                history.replaceState(null, '', '/you-are-not-bibek');
                document.title = 'You are not Bibek';
                document.body.dataset.page = 'rejected';
                document.querySelector('h1').textContent = 'You are not Bibek';
                feedback('rejected');
            }, reducedMotion.matches ? 0 : 650);
        }
    }
    tabs?.addEventListener('message', ({ data }) => {
        if (data === 'authenticated' || data === 'rejected') finish(data, false);
    }, { signal: listeners.signal });
    async function post(path, code) {
        return fetch(path, {
            method: 'POST', cache: 'no-store', mode: 'same-origin', redirect: 'error',
            signal: AbortSignal.any([listeners.signal, AbortSignal.timeout(10000)]),
            ...(code === undefined ? {} : { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ code }) }),
        });
    }
    async function submit(code) {
        pending = true;
        buffer = '';
        feedback('submit');
        try {
            if (!initialized) {
                const response = await navigator.locks.request('shahbibek-browser', { signal: listeners.signal }, () => post('/api/auth/browser'));
                if (!response.ok) throw new Error();
                initialized = true;
            }
            const response = await post('/api/auth/verify', code);
            if (!response.ok) throw new Error();
            const result = await response.json();
            if (stopped) return;
            if (result.state === 'incorrect') {
                reset();
                feedback('incorrect');
            } else if (result.state === 'authenticated' || result.state === 'rejected') {
                finish(result.state);
            } else throw new Error();
        } catch {
            if (!stopped) {
                reset();
                feedback('error');
            }
        } finally {
            pending = false;
        }
    }
    document.addEventListener('keydown', event => {
        if (pending || event.repeat || event.isComposing || event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return;
        if (event.key === 'Backspace') {
            if (count) {
                event.preventDefault();
                buffer = buffer.slice(0, -1);
                count--;
                feedback('backspace', count);
            }
        } else if (event.key === 'Escape') {
            if (count) {
                event.preventDefault();
                reset();
                feedback('clear');
            }
        } else if (/^[0-9]$/.test(event.key)) {
            buffer += event.key;
            count++;
            feedback('digit', count);
            if (count === 6) void submit(buffer);
        }
    }, { signal: listeners.signal });
    window.addEventListener('pagehide', reset, { signal: listeners.signal });
})();
