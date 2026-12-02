(() => {
    const canvas = document.querySelector('canvas');
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    // Refined dark-mode palette
    const PALETTE = [
        '#94a3b8', // Soft Silver / Slate
        '#818cf8', // Indigo
        '#38bdf8', // Cool Cyan
        '#a78bfa', // Dusty Violet
        '#fbbf24', // Warm Amber
        '#fb7185'  // Soft Rose
    ];
    const DANGER_PALETTE = [
        '#ef4444', // Crimson
        '#dc2626', // Deep Red
        '#b91c1c', // Dark Scarlet
        '#ea580c', // Burnt Orange
        '#d97706', // Burnt Amber
        '#e11d48', // Rose-Red
        '#991b1b'  // Muted Blood Red
    ];

    // 10 distinct outlined geometric primitives
    const SHAPE_TYPES = [
        'circle',
        'triangle',
        'square',
        'roundedRect',
        'pentagon',
        'hexagon',
        'diamond',
        'capsule',
        'plus',
        'arc'
    ];
    const DANGER_SHAPE_TYPES = [
        'triangle',
        'diamond',
        'xmark',
        'hexagon',
        'pentagon',
        'square',
        'chevron',
        'arc',
        'circle',
        'exclamationDash'
    ];

    let danger = document.body.dataset.page === 'rejected';

    // Viewport & pointer state
    let width = window.innerWidth || document.documentElement.clientWidth || 800;
    let height = window.innerHeight || document.documentElement.clientHeight || 600;
    let dpr = Math.min(window.devicePixelRatio || 1, 2);

    const pointer = {
        x: -9999,
        y: -9999,
        active: false
    };

    let shapes = [];
    const animationConfig = { digitPulseDuration: 200, digitPeakScale: 1.15, digitOpacityIncrease: 0.25 };
    let digitFeedback = { shapes: [], at: -Infinity, contraction: false };
    let clearAt = -Infinity;
    let incorrectAt = -Infinity;
    let errorAt = -Infinity;
    let authenticatedAt = -Infinity;

    function ease(value) {
        const clamped = Math.max(0, Math.min(1, value));
        return clamped * clamped * (3 - 2 * clamped);
    }

    function wave(elapsed, duration) {
        return elapsed > 0 && elapsed < duration ? Math.sin(Math.PI * elapsed / duration) : 0;
    }

    /**
     * Random float in [min, max)
     */
    function rand(min, max) {
        return Math.random() * (max - min) + min;
    }

    /**
     * Pick random element from an array
     */
    function pick(arr) {
        return arr[Math.floor(Math.random() * arr.length)];
    }

    /**
     * Represents a single floating outlined geometric shape.
     */
    class GeometricShape {
        constructor() {
            this.type = pick(danger ? DANGER_SHAPE_TYPES : SHAPE_TYPES);
            this.color = pick(danger ? DANGER_PALETTE : PALETTE);

            // Depth factor for subtle parallax & size variation
            this.depth = rand(0.45, 1.0);

            // Base size scaled by depth
            this.size = (danger ? rand(18, 46) : rand(20, 48)) * this.depth;

            // Clearly visible stroke opacity (0.35 to 0.72)
            this.opacity = rand(0.35, 0.72);

            // Initial placement anywhere across the viewport
            this.x = rand(0, width);
            this.y = rand(0, height);

            // Smooth continuous drift velocity
            const angle = rand(0, Math.PI * 2);
            const speed = (danger ? rand(0.48, 1.25) : rand(0.3, 0.85)) * (0.55 + 0.55 * this.depth);
            this.baseVx = Math.cos(angle) * speed;
            this.baseVy = Math.sin(angle) * speed;

            // Interactive repulsion offset velocity
            this.pushVx = 0;
            this.pushVy = 0;

            // Gentle continuous rotation
            this.rotation = rand(0, Math.PI * 2);
            this.rotationSpeed = danger
                ? rand(-0.015, 0.015) * (0.55 + 0.45 * this.depth)
                : rand(-0.009, 0.009) * (0.5 + 0.5 * this.depth);

            // Crisp outline stroke weight (1.5px to 2.25px)
            this.lineWidth = rand(1.5, 2.25);
        }

        /**
         * Update position, pointer interaction, rotation, and edge wrapping.
         */
        update(dtFactor) {
            if (pointer.active) {
                const dx = this.x - pointer.x;
                const dy = this.y - pointer.y;
                const distSq = dx * dx + dy * dy;
                const maxDist = (danger ? 175 : 170) + this.size * 0.5;

                if (distSq < maxDist * maxDist && distSq > 0.001) {
                    const dist = Math.sqrt(distSq);
                    const force = (1 - dist / maxDist) * (danger ? 0.48 : 0.42) * this.depth;
                    this.pushVx += (dx / dist) * force * dtFactor;
                    this.pushVy += (dy / dist) * force * dtFactor;
                }
            }

            // Smooth exponential damping
            const damping = Math.pow(danger ? 0.93 : 0.94, dtFactor);
            this.pushVx *= damping;
            this.pushVy *= damping;

            // Advance position and rotation
            this.x += (this.baseVx + this.pushVx) * dtFactor;
            this.y += (this.baseVy + this.pushVy) * dtFactor;
            this.rotation += this.rotationSpeed * dtFactor;

            // Seamless screen edge wrapping
            const margin = this.size * 1.5;
            if (this.x < -margin) this.x = width + margin;
            else if (this.x > width + margin) this.x = -margin;

            if (this.y < -margin) this.y = height + margin;
            else if (this.y > height + margin) this.y = -margin;
        }

        /**
         * Draw the outlined primitive (stroke only, no fill).
         */
        draw(context, effect) {
            const { pulse, ripple, resolve, digit, contraction, clearRipple } = effect;
            const dx = this.x - width / 2;
            const dy = this.y - height / 2;
            const distance = Math.hypot(dx, dy) || 1;
            context.save();
            context.translate(
                this.x + (width / 2 - this.x) * resolve * 0.14 + dx / distance * clearRipple * 8,
                this.y + (height / 2 - this.y) * resolve * 0.14 + dy / distance * clearRipple * 8,
            );
            context.rotate(this.rotation);
            context.globalAlpha = Math.min(1,
                this.opacity * (1 + digit * animationConfig.digitOpacityIncrease) + pulse * 0.1 + ripple * 0.18,
            ) * (1 - resolve);
            context.strokeStyle = ripple > 0.15 ? '#fb7185' : this.color;
            context.lineWidth = this.lineWidth;
            context.lineCap = 'round';
            context.lineJoin = danger ? 'miter' : 'round';

            const s = this.size * (1 + digit * (animationConfig.digitPeakScale - 1) - contraction * 0.08 + pulse * 0.10 - ripple * 0.22);

            switch (this.type) {
                case 'circle': {
                    context.beginPath();
                    context.arc(0, 0, s * (danger ? 0.44 : 0.48), 0, Math.PI * 2);
                    context.stroke();
                    break;
                }

                case 'triangle': {
                    this.tracePolygon(context, 3, s * 0.58);
                    context.stroke();
                    break;
                }

                case 'square': {
                    const half = s * (danger ? 0.42 : 0.44);
                    context.strokeRect(-half, -half, half * 2, half * 2);
                    break;
                }

                case 'roundedRect': {
                    const w = s * 1.05;
                    const h = s * 0.68;
                    this.traceRoundedRect(context, -w / 2, -h / 2, w, h, s * 0.16);
                    context.stroke();
                    break;
                }

                case 'pentagon': {
                    this.tracePolygon(context, 5, s * 0.52);
                    context.stroke();
                    break;
                }

                case 'hexagon': {
                    this.tracePolygon(context, 6, s * 0.52);
                    context.stroke();
                    break;
                }

                case 'diamond': {
                    const rx = s * (danger ? 0.36 : 0.4);
                    const ry = s * (danger ? 0.62 : 0.58);
                    context.beginPath();
                    context.moveTo(0, -ry);
                    context.lineTo(rx, 0);
                    context.lineTo(0, ry);
                    context.lineTo(-rx, 0);
                    context.closePath();
                    context.stroke();
                    break;
                }

                case 'capsule': {
                    const w = s * 1.15;
                    const h = s * 0.46;
                    this.traceRoundedRect(context, -w / 2, -h / 2, w, h, h / 2);
                    context.stroke();
                    break;
                }

                case 'plus': {
                    const arm = s * 0.42;
                    context.beginPath();
                    context.moveTo(-arm, 0);
                    context.lineTo(arm, 0);
                    context.moveTo(0, -arm);
                    context.lineTo(0, arm);
                    context.stroke();
                    break;
                }

                case 'xmark': {
                    const arm = s * 0.38;
                    context.beginPath();
                    context.moveTo(-arm, -arm);
                    context.lineTo(arm, arm);
                    context.moveTo(arm, -arm);
                    context.lineTo(-arm, arm);
                    context.stroke();
                    break;
                }

                case 'chevron': {
                    const w = s * 0.48;
                    const h = s * 0.34;
                    context.beginPath();
                    context.moveTo(-w, h);
                    context.lineTo(0, -h);
                    context.lineTo(w, h);
                    context.stroke();
                    break;
                }

                case 'exclamationDash': {
                    // Sharp vertical bar + small hollow dot outline below
                    context.beginPath();
                    context.moveTo(0, -s * 0.52);
                    context.lineTo(0, s * 0.16);
                    context.stroke();

                    context.beginPath();
                    context.arc(0, s * 0.44, Math.max(2, s * 0.09), 0, Math.PI * 2);
                    context.stroke();
                    break;
                }

                case 'arc': {
                    context.beginPath();
                    context.arc(0, 0, s * 0.48, 0, Math.PI * (danger ? 1.15 : 1.2));
                    context.stroke();
                    break;
                }
            }

            context.restore();
        }

        tracePolygon(context, sides, radius) {
            context.beginPath();
            for (let i = 0; i < sides; i++) {
                const a = (i * 2 * Math.PI) / sides - Math.PI / 2;
                const px = Math.cos(a) * radius;
                const py = Math.sin(a) * radius;
                if (i === 0) context.moveTo(px, py);
                else context.lineTo(px, py);
            }
            context.closePath();
        }

        traceRoundedRect(context, x, y, w, h, r) {
            const radius = Math.min(r, w / 2, h / 2);
            context.beginPath();
            context.moveTo(x + radius, y);
            context.lineTo(x + w - radius, y);
            context.quadraticCurveTo(x + w, y, x + w, y + radius);
            context.lineTo(x + w, y + h - radius);
            context.quadraticCurveTo(x + w, y + h, x + w - radius, y + h);
            context.lineTo(x + radius, y + h);
            context.quadraticCurveTo(x, y + h, x, y + h - radius);
            context.lineTo(x, y + radius);
            context.quadraticCurveTo(x, y, x + radius, y);
            context.closePath();
        }
    }

    /**
     * Target 55 to 70 shapes based on viewport area (minimum 50).
     */
    function getTargetShapeCount() {
        const area = width * height;
        return danger
            ? Math.max(55, Math.min(75, Math.round(area / 18500)))
            : Math.max(50, Math.min(70, Math.round(area / 20000)));
    }

    /**
     * Properly size canvas for high-DPI displays and populate shapes.
     */
    function resizeCanvas() {
        width = window.innerWidth || document.documentElement.clientWidth || 800;
        height = window.innerHeight || document.documentElement.clientHeight || 600;
        dpr = Math.min(window.devicePixelRatio || 1, 2);

        canvas.width = Math.floor(width * dpr);
        canvas.height = Math.floor(height * dpr);

        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

        const targetCount = getTargetShapeCount();
        if (shapes.length < targetCount) {
            while (shapes.length < targetCount) {
                shapes.push(new GeometricShape());
            }
        } else if (shapes.length > targetCount) {
            shapes.length = targetCount;
        }
    }

    // Mouse & touch interaction listeners
    window.addEventListener('mousemove', (e) => {
        pointer.x = e.clientX;
        pointer.y = e.clientY;
        pointer.active = true;
    }, { passive: true });

    window.addEventListener('mouseleave', () => {
        pointer.active = false;
    }, { passive: true });

    window.addEventListener('touchstart', (e) => {
        if (e.touches && e.touches.length > 0) {
            pointer.x = e.touches[0].clientX;
            pointer.y = e.touches[0].clientY;
            pointer.active = true;
        }
    }, { passive: true });

    window.addEventListener('touchmove', (e) => {
        if (e.touches && e.touches.length > 0) {
            pointer.x = e.touches[0].clientX;
            pointer.y = e.touches[0].clientY;
            pointer.active = true;
        }
    }, { passive: true });

    window.addEventListener('touchend', () => {
        pointer.active = false;
    }, { passive: true });



    const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
    let lastTime = performance.now();
    let frame;

    function draw(dtFactor, now = performance.now()) {
        ctx.clearRect(0, 0, width, height);
        const motion = !reducedMotion.matches && !danger;
        const pulse = motion ? wave(now - errorAt, 900) * 0.5 : 0;
        const resolve = motion && Number.isFinite(authenticatedAt) ? ease((now - authenticatedAt) / 550) : 0;
        const radius = Math.hypot(width, height) / 2;
        for (const shape of shapes) {
            if (dtFactor) shape.update(dtFactor);
            const distance = Math.hypot(shape.x - width / 2, shape.y - height / 2);
            const ripple = motion ? wave(now - incorrectAt - 430 * distance / radius, 210) : 0;
            const feedbackWave = motion && digitFeedback.shapes.includes(shape)
                ? wave(now - digitFeedback.at, animationConfig.digitPulseDuration) : 0;
            const clearRipple = motion ? wave(now - clearAt - 300 * distance / radius, 250) : 0;
            shape.draw(ctx, { pulse, ripple, resolve,
                digit: digitFeedback.contraction ? 0 : feedbackWave,
                contraction: digitFeedback.contraction ? feedbackWave : 0, clearRipple });
        }
    }

    function animate(now) {
        draw(Math.min(now - lastTime, 50) / 16.6667, now);
        lastTime = now;
        frame = window.requestAnimationFrame(animate);
    }

    function refresh() {
        window.cancelAnimationFrame(frame);
        resizeCanvas();
        draw(0);
        if (!reducedMotion.matches) {
            lastTime = performance.now();
            frame = window.requestAnimationFrame(animate);
        }
    }

    window.addEventListener('resize', refresh);
    window.addEventListener('touchcancel', () => { pointer.active = false; }, { passive: true });
    reducedMotion.addEventListener('change', refresh);
    if (!danger) {
        function selectFeedback(count, contraction = false) {
            const heading = document.querySelector('h1')?.getBoundingClientRect();
            const x = heading ? heading.left + heading.width / 2 : width / 2;
            const y = heading ? heading.top + heading.height / 2 : height / 2;
            digitFeedback = {
                shapes: [...shapes].sort((a, b) =>
                    Math.hypot(a.x - x, a.y - y) - Math.hypot(b.x - x, b.y - y)
                ).slice(0, count),
                at: performance.now(), contraction,
            };
        }
        window.addEventListener('bibek:digit', ({ detail }) => selectFeedback(detail));
        window.addEventListener('bibek:backspace', ({ detail }) => selectFeedback(detail, true));
        window.addEventListener('bibek:clear', () => {
            digitFeedback.shapes = [];
            clearAt = performance.now();
        });
        window.addEventListener('bibek:incorrect', () => {
            incorrectAt = performance.now();
            if (reducedMotion.matches) draw(0);
        });
        window.addEventListener('bibek:error', () => { errorAt = performance.now(); });
        window.addEventListener('bibek:authenticated', () => {
            authenticatedAt = performance.now();
        });
        window.addEventListener('bibek:rejected', () => {
            danger = true;
            shapes = [];
            refresh();
        }, { once: true });
    }
    refresh();
})();
