// ============================================================
// NOVA — JARVIS Dashboard Frontend
// WebSocket client, voice controls, chat rendering, mic meter
// ============================================================

(() => {
  const WS_URL = `ws://${window.location.host}/ws`;

  // ---- DOM refs ----
  const chatInput = document.getElementById('chat-input');
  const btnSend = document.getElementById('btn-send');
  const btnListen = document.getElementById('btn-listen');
  const btnSpeakToggle = document.getElementById('btn-speak-toggle');
  const btnClearVt = document.getElementById('btn-clear-vt');
  const chatScroll = document.getElementById('chat-scroll');
  const vtScroll = document.getElementById('vt-scroll');
  const voiceStateEl = document.getElementById('voice-state');
  const micLevelEl = document.getElementById('mic-level');
  const voiceMeterFill = document.getElementById('voice-meter-fill');
  const voiceChip = document.getElementById('voice-chip');
  const hudTime = document.getElementById('hud-time');
  const welcomeMsg = document.getElementById('welcome-msg');

  // ---- State ----
  let ws = null;
  let wsReconnectTimer = null;
  let speakReplies = true;
  let listening = false;

  // ---- Clock ----
  function tickClock() {
    const now = new Date();
    hudTime.textContent = now.toLocaleTimeString('en-US', { hour12: false });
  }
  setInterval(tickClock, 1000);
  tickClock();

  // ---- WebSocket ----
  function connect() {
    ws = new WebSocket(WS_URL);

    ws.onopen = () => {
      console.log('[WS] connected');
      wsReconnectTimer = null;
      appendSystem('JARVIS interface connected.');
    };

    ws.onclose = () => {
      console.log('[WS] closed');
      ws = null;
      appendSystem('JARVIS interface disconnected. Reconnecting…', 'warn');
      if (!wsReconnectTimer) {
        wsReconnectTimer = setTimeout(connect, 2000);
      }
    };

    ws.onerror = (e) => {
      console.error('[WS] error', e);
    };

    ws.onmessage = (event) => {
      try {
        const msg = JSON.parse(event.data);
        handleServerMsg(msg);
      } catch (e) {
        console.error('[WS] bad message', event.data, e);
      }
    };
  }

  function send(obj) {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(obj));
    }
  }

  // ---- Message handlers ----
  function handleServerMsg(msg) {
    switch (msg.type) {
      case 'delta': {
        // Streamed assistant text — append to last assistant bubble
        const last = chatScroll.lastElementChild;
        if (last && last.classList.contains('msg') && last.classList.contains('assistant') && last.dataset.streaming === '1') {
          const body = last.querySelector('.msg-text');
          if (body) body.textContent += msg.text;
          chatScroll.scrollTop = chatScroll.scrollHeight;
        } else {
          appendAssistant(msg.text, true);
        }
        break;
      }
      case 'toast': {
        appendSystem(msg.message, msg.kind || 'info');
        break;
      }
      case 'voice_state': {
        voiceStateEl.textContent = msg.state.toUpperCase();
        voiceChip.textContent = msg.state.toUpperCase();
        voiceChip.className = 'voice-state-chip ' + msg.state;
        const pct = Math.round((msg.level || 0) * 100);
        micLevelEl.textContent = `MIC: ${pct}%`;
        voiceMeterFill.style.width = `${pct}%`;
        if (msg.state === 'listening') {
          btnListen.classList.add('listening');
          btnListen.textContent = 'LISTENING…';
        } else {
          btnListen.classList.remove('listening');
          btnListen.textContent = 'LISTEN (F5)';
        }
        if (msg.state === 'speaking') {
          btnListen.classList.remove('listening');
          btnListen.textContent = 'SPEAKING…';
        }
        break;
      }
      case 'voice_transcript': {
        // User utterance heard from mic — add to main chat + voice transcript
        appendUser(msg.text, true);
        recordVoiceTurn(msg.text, '');
        break;
      }
      case 'error': {
        appendSystem(msg.message, 'error');
        break;
      }
    }
  }

  // ---- Chat rendering ----
  function appendSystem(text, kind = 'info') {
    const div = document.createElement('div');
    div.className = 'msg system';
    div.innerHTML = `
      <div class="msg-avatar">NOVA</div>
      <div class="msg-body">
        <div class="msg-text">${escapeHtml(text)}</div>
        <div class="msg-time">${timeStamp()}</div>
      </div>
    `;
    chatScroll.appendChild(div);
    chatScroll.scrollTop = chatScroll.scrollHeight;
  }

  function appendUser(text, streaming = false) {
    // Remove welcome msg if present
    if (welcomeMsg) { welcomeMsg.remove(); welcomeMsg = null; }
    const div = document.createElement('div');
    div.className = 'msg user';
    div.innerHTML = `
      <div class="msg-avatar">USER</div>
      <div class="msg-body">
        <div class="msg-text">${escapeHtml(text)}</div>
        <div class="msg-time">${timeStamp()}</div>
      </div>
    `;
    chatScroll.appendChild(div);
    chatScroll.scrollTop = chatScroll.scrollHeight;
  }

  function appendAssistant(text, streaming = false) {
    // Remove welcome msg if present
    if (welcomeMsg) { welcomeMsg.remove(); welcomeMsg = null; }
    const div = document.createElement('div');
    div.className = `msg assistant${streaming ? ' streaming' : ''}`;
    div.dataset.streaming = streaming ? '1' : '0';
    div.innerHTML = `
      <div class="msg-avatar">JARVIS</div>
      <div class="msg-body">
        <div class="msg-text">${escapeHtml(text)}</div>
        <div class="msg-time">${timeStamp()}</div>
      </div>
    `;
    chatScroll.appendChild(div);
    chatScroll.scrollTop = chatScroll.scrollHeight;
  }

  // ---- Voice transcript (USER vs SPOKEN REPLY) ----
  function recordVoiceTurn(userText, replyText) {
    // Remove empty placeholder
    const empty = vtScroll.querySelector('.vt-empty');
    if (empty) empty.remove();

    const turn = document.createElement('div');
    turn.className = 'vt-turn';
    turn.innerHTML = `
      <div class="vt-line">
        <span class="vt-user">&gt; ${escapeHtml(userText)}</span>
        <span class="vt-reply">${escapeHtml(replyText)}</span>
      </div>
      <div class="vt-time">${timeStamp()}</div>
    `;
    vtScroll.appendChild(turn);
    vtScroll.scrollTop = vtScroll.scrollHeight;
  }

  function appendSpokenReply(text) {
    // Append to last turn's reply column
    const turns = vtScroll.querySelectorAll('.vt-turn');
    if (turns.length === 0) {
      recordVoiceTurn('', text);
      return;
    }
    const last = turns[turns.length - 1];
    const replyEl = last.querySelector('.vt-reply');
    if (replyEl) {
      replyEl.textContent = (replyEl.textContent ? replyEl.textContent + ' ' : '') + text;
    }
    vtScroll.scrollTop = vtScroll.scrollHeight;
  }

  // ---- Input handling ----
  function handleSend() {
    const text = chatInput.value.trim();
    if (!text) return;
    chatInput.value = '';
    send({ type: 'chat', text });
  }

  btnSend.addEventListener('click', handleSend);
  chatInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') handleSend();
  });

  // ---- Voice controls ----
  btnListen.addEventListener('click', () => {
    send({ type: 'voice_toggle' });
    listening = !listening;
  });

  btnSpeakToggle.addEventListener('click', () => {
    speakReplies = !speakReplies;
    btnSpeakToggle.classList.toggle('on', speakReplies);
    btnSpeakToggle.textContent = speakReplies ? 'REPLIES: ON' : 'REPLIES: OFF';
    btnSpeakToggle.classList.toggle('off', !speakReplies);
    send({ type: 'voice_speak', on: speakReplies });
  });

  btnClearVt.addEventListener('click', () => {
    vtScroll.innerHTML = '';
    send({ type: 'voice_chat_clear' });
    const empty = document.createElement('div');
    empty.className = 'vt-empty';
    empty.textContent = 'Voice transcript cleared.';
    vtScroll.appendChild(empty);
  });

  // ---- Helpers ----
  function timeStamp() {
    return new Date().toLocaleTimeString('en-US', { hour12: false });
  }

  function escapeHtml(text) {
    return String(text)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#039;');
  }

  // ---- Boot ----
  connect();

  // Expose for console debugging
  window.nova = { send, connect, speakReplies: () => speakReplies };

})();
