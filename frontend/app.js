/**
 * Entry point: DOM refs, fetch models, init.
 */

import { state } from './state.js';
import { api } from './config.js';
import { toggleSidebar, fetchConversations } from './sidebar.js';
import { showConversation } from './conversation.js';
import { loadUserBackground } from './settings.js';
import { setConversationId } from './branching.js';
import { sendMessage } from './conversation.js';

const { models, isFetchingConversation, isSending } = state;

const messageInput = document.getElementById('message-input');
const sendBtn = document.getElementById('send-btn');
const newConvBtn = document.getElementById('new-conv-btn');
const settingsBtn = document.getElementById('settings-btn');
const settingsPanel = document.getElementById('settings-panel');

// Wire conversation module functions to global scope for inline onclick handlers.
window._showConversation = showConversation;
window._sendMessage = sendMessage;

/**
 * Fetch available models from the backend and update the dropdown.
 */
async function fetchModels() {
    try {
        const response = await fetch(api('/models'));
        if (!response.ok) {
            let errMsg = `HTTP ${response.status}`;
            try {
                const data = await response.json();
                errMsg = data.details || data.error || errMsg;
            } catch {
                errMsg = (await response.text().then(t => t.trim())) || errMsg;
            }
            document.getElementById('status-text').innerText = `Models: ${errMsg}`;
            console.error('fetchModels failed:', errMsg);
            return;
        }
        const data = await response.json();
        if (!data.models || !Array.isArray(data.models)) {
            const badResp = JSON.stringify(data).slice(0, 200);
            document.getElementById('status-text').innerText = 'Models: unexpected response format';
            console.error('fetchModels failed: missing models array in response:', badResp);
            return;
        }
        models.length = 0;
        data.models.forEach(m => {
            models.push(m);
        });
        updateModelDropdown();
        document.getElementById('status-text').innerText = "Ready";
    } catch (err) {
        document.getElementById('status-text').innerText = `Models: ${err.message || 'unknown error'}`;
        console.error('fetchModels failed:', err);
    }
}

/**
 * Update the model dropdown with available models.
 */
function updateModelDropdown() {
    const modelSelect = document.getElementById('model-select');
    modelSelect.innerHTML = '';
    models.forEach(m => {
        const opt = document.createElement('option');
        opt.value = m.id;
        opt.innerText = m.name;
        modelSelect.appendChild(opt);
    });
}

/**
 * Handle sending a message.
 */
function handleSendMessage() {
    const text = messageInput.value.trim();
    if (!text) return;
    messageInput.value = '';
    window._sendMessage(text);
}

/**
 * Handle keyboard input.
 */
function handleKeyDown(e) {
    if (e.key === 'Enter' && !e.shiftKey) {
        e.preventDefault();
        handleSendMessage();
    }
}

/**
 * Initialize the application.
 */
async function init() {
    // Load user settings.
    loadUserBackground();

    // Fetch models and conversations.
    await fetchModels();
    await fetchConversations();

    // Wire sidebar to conversation module.
    setOnConversationSelected(showConversation);

    // Set up event listeners.
    sendBtn.onclick = handleSendMessage;
    messageInput.onkeydown = handleKeyDown;
    toggleSidebar(); // Re-apply sidebar state.
    settingsBtn.onclick = () => {
        settingsPanel.style.display = settingsPanel.style.display === 'block' ? 'none' : 'block';
    };
    newConvBtn.onclick = async () => {
        // Create a new conversation.
        try {
            const response = await fetch(api('/conversations'), {
                method: 'POST',
            });
            const data = await response.json();
            setConversationId(data.id);
            // Clear state.
            for (const key in messageById) {
                delete messageById[key];
            }
            activePath.length = 0;
            // Re-fetch conversations.
            await fetchConversations();
        } catch (err) {
            console.error('Failed to create new conversation:', err);
        }
    };
}

// Run init.
init();
