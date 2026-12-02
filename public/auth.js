(() => {
    const field = document.getElementById('totp-code');
    const controls = document.getElementById('auth');
    const status = document.getElementById('auth-status');
    const listeners = new AbortController();
    const options = { signal: listeners.signal };
    const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
    let tabs;
    let initialized = false;
    let stopped = false;

    function feedback(type, detail) {
        window.dispatchEvent(new CustomEvent('bibek:' + type, { detail }));
    }

    function stop() {
        stopped = true;
        listeners.abort();
        tabs?.close();
        field.value = '';
        field.disabled = true;
        field.hidden = true;
    }

    function finish(state, announce = true) {
        if (announce) tabs.postMessage(state);
        stop();
        status.textContent = '';
        if (state === 'authenticated') {
            document.body.dataset.page = 'authenticated';
            feedback('authenticated');
            window.setTimeout(() => location.replace('/dashboard/'), reducedMotion.matches ? 0 : 550);
        } else {
            feedback('incorrect');
            window.setTimeout(() => {
                const heading = 'You are not Bibek';
                history.replaceState(null, '', '/you-are-not-bibek');
                document.title = heading;
                document.body.dataset.page = 'rejected';
                const title = document.querySelector('h1');
                title.textContent = heading;
                title.tabIndex = -1;
                title.focus({ preventScroll: true });
                controls.remove();
                feedback('rejected');
            }, reducedMotion.matches ? 0 : 650);
        }
    }

    function post(path, code) {
        const request = {
            method: 'POST',
            cache: 'no-store',
            mode: 'same-origin',
            redirect: 'error',
            signal: AbortSignal.any([listeners.signal, AbortSignal.timeout(10000)]),
        };
        if (code !== undefined) {
            request.headers = { 'Content-Type': 'application/json' };
            request.body = JSON.stringify({ code });
        }
        return fetch(path, request);
    }

    function fail(message) {
        stop();
        feedback('progress', 0);
        status.classList.add('visible');
        status.textContent = message;
    }

    async function submit(code) {
        field.readOnly = true;
        field.value = '';
        status.textContent = 'Checking code…';
        feedback('submit');
        try {
            if (!initialized) {
                // Serialize initial cookie issuance across same-origin tabs.
                const response = await navigator.locks.request(
                    'shahbibek-browser', { signal: listeners.signal }, () => post('/api/auth/browser'),
                );
                if (stopped) return;
                if (response.status === 429) {
                    fail('Too many requests. Wait a minute and reload to try again.');
                    return;
                }
                if (!response.ok) throw new Error('Browser initialization failed');
                initialized = true;
            }
            const response = await post('/api/auth/verify', code);
            if (stopped) return;
            if (response.status === 429) {
                fail('Too many requests. Wait a minute and reload to try again.');
                return;
            }
            if (!response.ok) throw new Error('Authentication request failed');
            const result = await response.json();
            if (stopped) return;
            if (result.state === 'incorrect') {
                feedback('incorrect');
                const attempts = result.remaining === 1 ? 'attempt' : 'attempts';
                status.textContent = `Code incorrect. ${result.remaining} ${attempts} left.`;
                status.classList.add('attempt-feedback');
                field.readOnly = false;
            } else if (result.state === 'authenticated' || result.state === 'rejected') {
                finish(result.state);
            } else {
                throw new Error('Unexpected authentication response');
            }
        } catch {
            if (!stopped) {
                fail('Authentication is unavailable. Reload to try again.');
            }
        }
    }

    if (!navigator.locks || !window.BroadcastChannel || !AbortSignal.any || !AbortSignal.timeout) {
        fail('Use a supported browser over a secure connection.');
        return;
    }
    tabs = new BroadcastChannel('shahbibek-auth');
    tabs.addEventListener('message', ({ data }) => {
        if (data === 'authenticated' || data === 'rejected') finish(data, false);
    }, options);
    field.disabled = false;
    if (!matchMedia('(pointer: coarse)').matches) {
        field.focus({ preventScroll: true });
        window.addEventListener('focus', () => {
            if (!stopped && !field.readOnly && (document.activeElement === document.body || document.activeElement === field)) {
                field.focus({ preventScroll: true });
            }
        }, options);
    }
    function readInput(event) {
        if (!event.isTrusted || event.isComposing || field.readOnly) return;
        const digits = field.value.replace(/[^0-9]/g, '');
        if (digits.length > 0) {
            status.textContent = '';
            status.classList.remove('attempt-feedback');
        }
        // Leave overlong input available for editing and require exactly six digits.
        if (field.value !== digits) field.value = digits;
        feedback('progress', Math.min(digits.length, 6));
        if (digits.length === 6) void submit(digits);
    }
    field.addEventListener('input', readInput, options);
    field.addEventListener('compositionend', readInput, options);
    window.addEventListener('pagehide', () => {
        field.value = '';
        feedback('progress', 0);
    }, options);
})();
