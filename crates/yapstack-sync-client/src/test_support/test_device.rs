// SPDX-License-Identifier: AGPL-3.0-only
//! A device that is only a client of the relay: it signs up or in, approves, removes, and really
//! changes the account's key, which no app does yet (CRYPTO_SPEC §16.6).

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use rand::RngCore;
use uuid::Uuid;
use yapstack_common::auth::{
    LoginBeginRequest, LoginBeginResponse, LoginFinishRequest, LoginFinishResponse, RosterEnvelope,
    RosterFetchResponse, RosterUploadRequest, RotateKeyRequest, RotateKeyResponse,
    RotationEnvelope, SignupRequest, TokenResponse,
};
use yapstack_common::sync::SYNC_CAPABILITY_HEADER;
use yapstack_crypto::roster::{RosterDeviceEntry, SignedRoster};
use yapstack_crypto::rotation::{
    next_epoch, seal_envelope, seal_vault_key, DeviceEnvelope, Keyring, Recipient, RotateClaim,
    VaultWrap,
};
use yapstack_crypto::{kdf, sign};

use crate::device_list::{sign_roster_for_upload, verify_roster_signed};
use crate::keys::open_served_vault_key;
use crate::relay::{base_url, send_json};
use crate::types::Session;
use crate::B64;

pub struct TestDevice {
    /// Its keys and its own list are those of the last thing it did itself.
    pub session: Session,
    password: String,
}

type Result<T> = std::result::Result<T, String>;

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

fn text(e: impl ToString) -> String {
    e.to_string()
}

fn array<const N: usize>(b64: &str) -> Result<[u8; N]> {
    let bytes = B64.decode(b64).map_err(text)?;
    bytes.try_into().map_err(|_| "wrong length".to_string())
}

/// `(auth_key, master_key)`.
fn password_keys(password: &str, salt: &[u8]) -> Result<(String, [u8; 32])> {
    let stretched = kdf::client_stretch(password.as_bytes(), salt).map_err(text)?;
    let (auth, master) = kdf::split_keys(&stretched);
    let master = master.try_into().map_err(|_| "wrong length")?;
    Ok((B64.encode(auth), master))
}

/// The request with the level a device that can follow a key change reports.
fn post(url: &str, path: &str, bearer: &str) -> reqwest::RequestBuilder {
    let rb = reqwest::Client::new()
        .post(format!("{}{path}", base_url(url)))
        .header(SYNC_CAPABILITY_HEADER, "2");
    if bearer.is_empty() {
        rb
    } else {
        rb.bearer_auth(bearer)
    }
}

fn signed_out(url: &str, email: &str) -> Session {
    Session {
        server_url: url.into(),
        email: email.into(),
        vault_key_b64: String::new(),
        epoch: 0,
        tenant_id: Uuid::nil(),
        bearer: String::new(),
        refresh_token: None,
        device_fingerprint: None,
        sync_enabled: true,
        client_id: Uuid::new_v4(),
        device_sk_b64: B64.encode(random::<32>()),
        salt_enc_b64: None,
        roster_counter: 0,
        roster_fingerprint: None,
        keyring_b64: None,
    }
}

impl TestDevice {
    pub async fn sign_up(url: &str, email: &str, password: &str) -> Result<Self> {
        let mut s = signed_out(url, email);
        let (salt, vault_key, code) = (random::<16>(), random::<32>(), random::<20>());
        let (auth_key, master) = password_keys(password, &salt)?;
        let (recovery_key, recovery_auth) = kdf::recovery_split(&code);
        let nil = Uuid::nil();
        let wrap = |kind, root: &[u8; 32]| {
            seal_vault_key(kind, root, &vault_key, nil.as_bytes(), 0)
                .map(|w| B64.encode(w))
                .map_err(text)
        };
        s.vault_key_b64 = B64.encode(vault_key);
        s.salt_enc_b64 = Some(B64.encode(salt));
        let first = SignedRoster {
            version: 1,
            tenant_id: nil,
            vault_key_epoch: 0,
            counter: 0,
            devices: vec![entry(&s)?],
        };
        let (device_list, signature, fingerprint) = sign_roster_for_upload(&first, &vault_key)?;
        let request = SignupRequest {
            email: email.into(),
            auth_key,
            recovery_auth_key: B64.encode(recovery_auth),
            salt_enc: B64.encode(salt),
            wrapped_vault_key_password: wrap(VaultWrap::Password, &master)?,
            wrapped_vault_key_recovery: wrap(VaultWrap::Recovery, &recovery_key)?,
            device_list: RosterEnvelope {
                device_list,
                signature,
                counter: 0,
                vault_key_epoch: 0,
                client_id: s.client_id,
                ed25519_pub: public_key(&s)?,
                label: "test client".into(),
                platform: "macos".into(),
            },
        };
        let tokens: TokenResponse = send_json(post(url, "/auth/signup", "").json(&request)).await?;
        s.tenant_id = tokens.tenant_id;
        s.bearer = tokens.access_token;
        s.refresh_token = Some(tokens.refresh_token);
        s.roster_fingerprint = Some(fingerprint);
        Ok(Self {
            session: s,
            password: password.into(),
        })
    }

    /// With the password, at any epoch. It then waits for [`Self::approve`].
    pub async fn sign_in(url: &str, email: &str, password: &str) -> Result<Self> {
        Self::finish_sign_in(signed_out(url, email), password).await
    }

    /// The device of `was` signs in again with the password and keeps only its identity, as after
    /// a sign-in that ran out. Its keys are those the relay's answer opens.
    pub async fn sign_in_again(was: &Session, password: &str) -> Result<Self> {
        let mut s = signed_out(&was.server_url, &was.email);
        s.client_id = was.client_id;
        s.device_sk_b64.clone_from(&was.device_sk_b64);
        Self::finish_sign_in(s, password).await
    }

    async fn finish_sign_in(mut s: Session, password: &str) -> Result<Self> {
        let (url, email) = (s.server_url.clone(), s.email.clone());
        let (url, email) = (url.as_str(), email.as_str());
        let begun: LoginBeginResponse =
            send_json(post(url, "/auth/login/begin", "").json(&LoginBeginRequest {
                email: email.into(),
            }))
            .await?;
        let salt = B64.decode(&begun.salt_enc).map_err(text)?;
        let (auth_key, master) = password_keys(password, &salt)?;
        let nonce = begun.nonce.ok_or("the relay sent no nonce")?;
        let seed = array(&s.device_sk_b64)?;
        let message = sign::login_pop_message(
            &B64.decode(&nonce).map_err(text)?,
            s.client_id.as_bytes(),
            &array(&public_key(&s)?)?,
            &email.to_lowercase(),
        );
        let request = LoginFinishRequest {
            email: email.into(),
            auth_key,
            client_id: Some(s.client_id),
            ed25519_pub: Some(public_key(&s)?),
            label: Some("test client".into()),
            platform: Some("macos".into()),
            nonce: Some(nonce),
            proof: Some(B64.encode(sign::sign_login_pop(&seed, &message))),
        };
        let answer: LoginFinishResponse =
            send_json(post(url, "/auth/login/finish", "").json(&request)).await?;
        let (key, list, fingerprint) = open_served_vault_key(
            VaultWrap::Password,
            &master,
            &answer.wrapped_vault_key_password,
            answer.tenant_id,
            &answer.device_list.ok_or("the relay sent no list")?,
            &answer.signature.ok_or("the relay sent no signature")?,
        )?;
        if let Some(wrapped) = answer.wrapped_keyring {
            let wrapped = B64.decode(wrapped).map_err(text)?;
            let tenant = answer.tenant_id;
            let keyring = Keyring::open(&key, &wrapped, tenant.as_bytes(), list.vault_key_epoch);
            s.set_keyring(&keyring.map_err(text)?);
        }
        s.vault_key_b64 = B64.encode(*key);
        s.epoch = list.vault_key_epoch;
        s.tenant_id = answer.tenant_id;
        s.bearer = answer.access_token;
        s.refresh_token = Some(answer.refresh_token);
        s.salt_enc_b64 = Some(answer.salt_enc);
        s.roster_counter = i64::try_from(list.counter).map_err(text)?;
        s.roster_fingerprint = Some(fingerprint);
        Ok(Self {
            session: s,
            password: password.into(),
        })
    }

    /// As the apps show and compare it.
    pub fn fingerprint(&self) -> Result<String> {
        let key = B64.decode(public_key(&self.session)?).map_err(text)?;
        Ok(crate::device_list::sha256_fingerprint(&key))
    }

    pub async fn approve(&mut self, new: &Session) -> Result<()> {
        let mut list = self.current_list().await?;
        list.devices.push(entry(new)?);
        self.upload(list, Vec::new()).await
    }

    pub async fn remove(&mut self, client_id: Uuid) -> Result<()> {
        let mut list = self.current_list().await?;
        list.devices.retain(|d| d.client_id != client_id);
        self.upload(list, vec![client_id]).await
    }

    async fn upload(&mut self, mut list: SignedRoster, revoked: Vec<Uuid>) -> Result<()> {
        list.counter += 1;
        list.tenant_id = self.session.tenant_id;
        let (device_list, signature, _) =
            sign_roster_for_upload(&list, &self.session.vault_key()?)?;
        let request = RosterUploadRequest {
            device_list,
            signature,
            counter: i64::try_from(list.counter).map_err(text)?,
            vault_key_epoch: i64::from(list.vault_key_epoch),
            active_devices: list.devices.iter().map(|d| d.client_id).collect(),
            current_auth_key: (!revoked.is_empty())
                .then(|| self.auth_and_master().map(|k| k.0))
                .transpose()?,
            revoked_devices: revoked,
        };
        let url = format!("{}/devices/roster", base_url(&self.session.server_url));
        let put = reqwest::Client::new()
            .put(url)
            .header(SYNC_CAPABILITY_HEADER, "2")
            .bearer_auth(&self.session.bearer);
        send_json::<serde_json::Value>(put.json(&request)).await?;
        self.session.roster_counter = request.counter;
        Ok(())
    }

    /// The account's list as the relay has it, which must be signed with this device's key.
    pub async fn current_list(&self) -> Result<SignedRoster> {
        let url = format!("{}/devices/roster", base_url(&self.session.server_url));
        let get = reqwest::Client::new()
            .get(url)
            .header(SYNC_CAPABILITY_HEADER, "2")
            .bearer_auth(&self.session.bearer);
        let served: RosterFetchResponse = send_json(get).await?;
        let key = self.session.vault_key()?;
        Ok(verify_roster_signed(Some(&served.device_list), Some(&served.signature), &key)?.0)
    }

    fn auth_and_master(&self) -> Result<(String, [u8; 32])> {
        let salt = self.session.salt_enc_b64.as_deref().unwrap_or_default();
        password_keys(&self.password, &B64.decode(salt).map_err(text)?)
    }

    /// Give the account a new key, for the devices of its current list. Returns the new recovery
    /// code.
    pub async fn change_key(&mut self) -> Result<[u8; 20]> {
        let mut list = self.current_list().await?;
        let s = &self.session;
        let (tenant, from_epoch) = (s.tenant_id, s.epoch);
        let (from_key, to_key, code) = (s.vault_key()?, random::<32>(), random::<20>());
        let to_epoch = next_epoch(from_epoch).map_err(text)?;
        list.counter += 1;
        list.vault_key_epoch = to_epoch;
        list.tenant_id = tenant;
        let (device_list, signature, fingerprint) = sign_roster_for_upload(&list, &to_key)?;

        let mut keyring = s.keyring()?;
        keyring.add(from_epoch, &from_key);
        let (auth_key, master) = self.auth_and_master()?;
        let (recovery_key, recovery_auth_key) = kdf::recovery_split(&code);
        let seal = |kind, root: &[u8; 32]| {
            seal_vault_key(kind, root, &to_key, tenant.as_bytes(), to_epoch).map_err(text)
        };
        let password_wrap = seal(VaultWrap::Password, &master)?;
        let recovery_wrap = seal(VaultWrap::Recovery, &recovery_key)?;
        let wrapped_keyring = keyring
            .seal(&to_key, tenant.as_bytes(), to_epoch)
            .map_err(text)?;
        let mut envelopes = Vec::new();
        for d in &list.devices {
            let to = Recipient {
                client_id: d.client_id.as_bytes(),
                public_key: &array(&d.ed25519_pub)?,
            };
            envelopes.push(DeviceEnvelope {
                client_id: d.client_id.into_bytes(),
                envelope: seal_envelope(tenant.as_bytes(), from_epoch, &from_key, &to_key, &to)
                    .map_err(text)?,
            });
        }
        envelopes.sort_by_key(|e| e.client_id);
        let proof = RotateClaim {
            tenant_id: tenant.as_bytes(),
            client_id: s.client_id.as_bytes(),
            from_epoch,
            list_signature: &array(&signature)?,
            wrapped_vault_key_password: &password_wrap,
            wrapped_vault_key_recovery: &recovery_wrap,
            recovery_auth_key: &recovery_auth_key,
            wrapped_keyring: &wrapped_keyring,
            envelopes: &envelopes,
        }
        .sign(&array(&s.device_sk_b64)?)
        .map_err(text)?;
        let request = RotateKeyRequest {
            from_epoch,
            device_list,
            signature,
            current_auth_key: auth_key,
            wrapped_vault_key_password: B64.encode(password_wrap),
            wrapped_vault_key_recovery: B64.encode(recovery_wrap),
            recovery_auth_key: B64.encode(recovery_auth_key),
            wrapped_keyring: B64.encode(wrapped_keyring),
            envelopes: envelopes
                .iter()
                .map(|e| RotationEnvelope {
                    client_id: Uuid::from_bytes(e.client_id),
                    envelope: B64.encode(e.envelope),
                })
                .collect(),
            proof: B64.encode(proof),
        };
        let done: RotateKeyResponse =
            send_json(post(&s.server_url, "/account/rotate", &s.bearer).json(&request)).await?;
        if done.vault_key_epoch != to_epoch {
            return Err(format!("the relay says epoch {}", done.vault_key_epoch));
        }
        let s = &mut self.session;
        s.set_keyring(&keyring);
        s.vault_key_b64 = B64.encode(to_key);
        s.epoch = to_epoch;
        s.roster_counter = i64::try_from(list.counter).map_err(text)?;
        s.roster_fingerprint = Some(fingerprint);
        Ok(code)
    }
}

fn public_key(s: &Session) -> Result<String> {
    let seed = array(&s.device_sk_b64)?;
    Ok(B64.encode(SigningKey::from_bytes(&seed).verifying_key()))
}

fn entry(s: &Session) -> Result<RosterDeviceEntry> {
    Ok(RosterDeviceEntry {
        client_id: s.client_id,
        ed25519_pub: public_key(s)?,
        label: "test client".into(),
        added_at: "2026-01-01T00:00:00Z".into(),
    })
}
