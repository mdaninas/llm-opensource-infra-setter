import { api, button, dialog, el, field, group, httpLink, notify } from '../ui.js';

const clientsPage = 'https://console.cloud.google.com/auth/clients';
const callbackMessages = {
  connected: 'Akun Google terhubung ke workspace.',
  denied: 'Koneksi dibatalkan. Anda dapat menghubungkan akun Google lagi.',
  expired: 'Sesi login sudah berakhir. Mulai lagi dari Hubungkan akun Google.',
  failed: 'Google gagal terhubung. Periksa konfigurasi aplikasi dan coba lagi.'
};

export function showGoogleResult() {
  const url = new URL(location.href);
  const result = url.searchParams.get('google_auth');
  if (!Object.hasOwn(callbackMessages, result)) return;
  url.searchParams.delete('google_auth');
  history.replaceState(history.state, '', url);
  notify(callbackMessages[result], result !== 'connected');
}

export function cloudAccess(auth, signal, refresh) {
  const oauth = auth.oauth || {};
  const hasGrant = oauth.connected || oauth.reconnect_required;
  // The server reports a host identity only when no connected Google account overrides it.
  const shell = auth.source === 'gcloud';
  const attached = shell || auth.source === 'metadata';
  const connected = oauth.connected && !oauth.reconnect_required;
  const stale = oauth.reconnect_required ? ' Login Google yang tersimpan sudah kedaluwarsa dan tidak dipakai.' : '';
  const title = shell ? 'Terhubung otomatis lewat Cloud Shell' : attached ? 'Identitas server Google Cloud'
    : connected ? 'Akun Google terhubung' : 'Hubungkan Google Cloud';
  const note = shell ? 'Deployment memakai akun ' + (auth.account || 'Cloud Shell') + ' yang sudah login di Cloud Shell. Tidak perlu login Google lagi.' + stale
    : attached ? 'Deployment memakai service account yang terpasang pada server dashboard.' + stale
    : connected ? 'Akun ini digunakan bersama untuk deployment dari workspace ini.'
    : auth.cloud_shell && !oauth.reconnect_required ? auth.message
    : oauth.reconnect_required ? 'Sesi Google telah berakhir. Hubungkan ulang akun untuk melanjutkan.'
    : oauth.env_managed && !oauth.configured ? (oauth.message || 'Konfigurasi OAuth pada server belum lengkap. Hubungi pengelola workspace.')
    : oauth.configured ? 'Masuk dengan akun yang memiliki akses ke project tujuan.'
    : 'Pengelola workspace perlu mendaftarkan aplikasi login Google satu kali.';
  const actions = group();
  if (hasGrant)
    actions.append(button('Putuskan koneksi', 'logout', () => confirmAccount(false), 'small'));
  if (oauth.configured && !connected)
    actions.append(button(oauth.reconnect_required ? 'Hubungkan ulang' : 'Hubungkan akun Google', 'external', () => confirmAccount(true), 'primary'));
  if (!oauth.env_managed && !hasGrant)
    actions.append(button(oauth.configured ? 'Edit konfigurasi OAuth' : 'Siapkan login Google', 'settings', configure, oauth.configured ? 'small' : 'primary'));
  const controls = attached || (auth.cloud_shell && !connected)
    ? el('details', {}, el('summary', {}, 'Gunakan akun Google lain'), actions,
      oauth.env_managed && !oauth.configured ? el('p', {}, oauth.message || 'Konfigurasi OAuth pada server belum lengkap.') : null)
    : actions;
  return el('div', { class: 'cloud-access' }, el('div', {}, el('h3', {}, title), el('p', {}, note)), controls);

  function configure() {
    const redirect = el('input', { type: 'url', readonly: true, value: location.origin + '/oauth/google/callback' });
    const client = el('input', { required: true, autocomplete: 'off', placeholder: '…apps.googleusercontent.com' });
    const secret = el('input', { required: true, type: 'password', autocomplete: 'new-password' });
    const submit = el('button', { class: 'btn primary', type: 'submit' }, 'Simpan konfigurasi');
    const form = el('form', { class: 'stack' },
      el('p', {}, 'Di Google Auth Platform, siapkan layar persetujuan dan buat OAuth client bertipe Web application. Tambahkan alamat berikut ke Authorized redirect URIs.'),
      httpLink(clientsPage, 'Buka Google Auth Platform'),
      field('Authorized redirect URI', redirect),
      field('Client ID', client), field('Client secret', secret), group(submit));
    const modal = dialog('Siapkan login Google', form);
    redirect.onclick = () => redirect.select();
    form.onsubmit = async event => {
      event.preventDefault();
      if (submit.disabled || !form.reportValidity()) return;
      submit.disabled = true;
      try {
        await api('/cloud/oauth/configure', { method: 'POST', signal, body: {
          client_id: client.value.trim(), client_secret: secret.value.trim(), redirect_uri: redirect.value
        } });
        secret.value = '';
        modal.close();
        notify('Konfigurasi tersimpan. Anda dapat menghubungkan akun Google sekarang.');
        await refresh();
      } catch (err) {
        if (!signal.aborted) notify(err.message, true);
      } finally { submit.disabled = false; }
    };
  }

  function confirmAccount(connect) {
    const submit = el('button', { type: 'submit', class: 'btn ' + (connect ? 'primary' : 'danger') },
      connect ? 'Lanjutkan ke Google' : 'Putuskan koneksi');
    const form = el('form', { class: 'stack' },
      el('p', {}, connect
        ? 'Semua pengguna yang dapat mengakses dashboard ini akan memakai akun Google yang Anda hubungkan untuk mengelola layanan dan menjalankan model pada project yang dapat diakses akun tersebut.'
        : 'Koneksi akun Google akan dilepas dari seluruh workspace. Layanan yang sudah dibuat tetap berjalan di Google Cloud dan dapat menimbulkan biaya.'),
      group(submit));
    const modal = dialog(connect ? 'Hubungkan akun untuk workspace ini?' : 'Putuskan akun Google?', form);
    form.onsubmit = async event => {
      event.preventDefault();
      if (submit.disabled) return;
      submit.disabled = true;
      try {
        const response = await api('/cloud/oauth/' + (connect ? 'start' : 'disconnect'),
          { method: 'POST', signal, body: { confirm: true } });
        if (signal.aborted) return;
        if (connect) {
          const url = new URL(response.url);
          if (url.origin !== 'https://accounts.google.com') throw new Error('Alamat login Google tidak valid.');
          location.assign(url.href);
        } else {
          modal.close();
          notify('Koneksi akun Google telah dilepas.');
          await refresh();
        }
      } catch (err) {
        if (!signal.aborted) notify(err.message, true);
      } finally { submit.disabled = false; }
    };
  }
}
