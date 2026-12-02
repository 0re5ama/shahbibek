(() => {
    const field = document.getElementById('sequence');
    const controls = document.getElementById('auth');
    const status = document.getElementById('auth-status');
    const listeners = new AbortController();
    const options = { signal: listeners.signal };
    const tabs = new BroadcastChannel('shahbibek-auth');
    const pending = [];
    let accepted = 0;
    let busy = false;
    let inFlight = false;
    let stopped = false;
    let initialized = false;

    function stop() {
        stopped = true;
        pending.length = 0;
        listeners.abort();
        tabs.close();
        field.value = '';
        field.disabled = true;
        field.closest('label').hidden = true;
    }

    function finish(state, announce = true) {
        if (announce) tabs.postMessage(state);
        stop();
        if (state === 'authenticated') {
            location.replace('/dashboard/');
        } else {
            const heading = 'You are not Bibek';
            // A bundled transition avoids another request after the rejection response.
            history.replaceState(null, '', '/you-are-not-bibek');
            document.title = heading;
            document.body.dataset.page = 'rejected';
            const title = document.querySelector('h1');
            title.textContent = heading;
            title.tabIndex = -1;
            title.focus({ preventScroll: true });
            controls.remove();
            window.dispatchEvent(new Event('bibek:rejected'));
        }
    }

    tabs.addEventListener('message', ({ data }) => {
        if (data === 'authenticated' || data === 'rejected') finish(data, false);
    }, options);

    function post(path, character) {
        const options = {
            method: 'POST',
            cache: 'no-store',
            mode: 'same-origin',
            redirect: 'error',
            signal: AbortSignal.any([listeners.signal, AbortSignal.timeout(10000)]),
        };
        if (character !== undefined) {
            options.headers = { 'Content-Type': 'application/json' };
            options.body = JSON.stringify({ character });
        }
        return fetch(path, options);
    }

    function rateLimited() {
        stop();
        status.textContent = 'Too many requests. Wait a minute and reload to try again.';
    }

    async function consume() {
        busy = true;
        try {
            if (!initialized) {
                // Cookie issuance is serialized before first input across same-origin tabs.
                const bootstrap = await navigator.locks.request('shahbibek-browser', () => post('/api/auth/browser'));
                if (stopped) return;
                if (bootstrap.status === 429) {
                    rateLimited();
                    return;
                }
                if (!bootstrap.ok) throw new Error('bootstrap failed');
                initialized = true;
            }
            while (!stopped && pending.length) {
                inFlight = true;
                const response = await post('/api/auth/character', pending.shift());
                if (stopped) return;
                if (response.status === 429) {
                    rateLimited();
                    return;
                }
                if (!response.ok) throw new Error('authentication request failed');
                const result = await response.json();
                if (result.state === 'reload') {
                    stop();
                    status.textContent = 'Reload to continue.';
                    return;
                }
                if (result.state !== 'pending') {
                    finish(result.state);
                    return;
                }
                accepted = result.accepted;
                inFlight = false;
            }
        } catch {
            if (!stopped) {
                stop();
                status.textContent = 'Authentication is unavailable. Reload to try again.';
            }
        } finally {
            inFlight = false;
            busy = false;
        }
    }

    if (!navigator.locks) {
        stop();
        status.textContent = 'Use a supported desktop browser over a secure connection.';
        return;
    }
    field.addEventListener('beforeinput', (event) => event.preventDefault(), options);
    field.addEventListener('input', () => { field.value = ''; }, options);
    field.addEventListener('keydown', (event) => {
        if (!event.isTrusted || document.activeElement !== field || event.repeat || event.isComposing ||
            event.ctrlKey || event.metaKey || event.altKey || [...event.key].length !== 1 ||
            /[\p{C}\p{Zl}\p{Zp}]/u.test(event.key)) return;
        event.preventDefault();
        if (accepted + pending.length + Number(inFlight) >= 30) return;
        pending.push(event.key);
        if (!busy) void consume();
    }, options);
})();
