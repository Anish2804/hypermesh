//! Picks a set of attestations the contract will accept, whatever the attesters send.

use std::collections::{BTreeMap, HashMap};

use alloy::primitives::{Address, Bytes};
use hm_attester::AttestRequest;
use hm_types::{Attestation, Fill, Origin};

/// Current committee of the verifier contract.
#[derive(Debug, Clone)]
pub struct Committee {
    /// Member addresses.
    pub signers: Vec<Address>,
    /// Signatures needed.
    pub threshold: usize,
}

/// A fill with enough valid signatures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quorum {
    /// The attested fill.
    pub fill: Fill,
    /// Exactly `threshold` signatures in ascending signer order.
    pub signatures: Vec<Bytes>,
}

/// Groups valid attestations by fill and returns the group that reaches the threshold. The
/// threshold is a strict majority, so at most one group can.
///
/// One invalid signature makes the contract reject the whole call, so bad ones are dropped here.
pub fn find_quorum(
    attestations: impl IntoIterator<Item = Attestation>,
    origin: &Origin,
    committee: &Committee,
    request: &AttestRequest,
) -> Option<Quorum> {
    let mut groups: HashMap<Fill, BTreeMap<Address, Bytes>> = HashMap::new();
    for a in attestations {
        let on_topic = a.fill.intentId == request.intent_id
            && a.fill.solver == request.solver
            && a.fill.escrow == origin.escrow;
        if !on_topic || !committee.signers.contains(&a.signer) || a.verify(origin).is_err() {
            tracing::warn!(signer = %a.signer, intent = %request.intent_id, "bad attestation");
            continue;
        }
        let signature = Bytes::from(a.signature.as_bytes().to_vec());
        groups
            .entry(a.fill)
            .or_default()
            .insert(a.signer, signature);
    }
    groups
        .into_iter()
        .find(|(_, signatures)| signatures.len() >= committee.threshold)
        .map(|(fill, signatures)| Quorum {
            fill,
            signatures: signatures.into_values().take(committee.threshold).collect(),
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use alloy::primitives::B256;
    use alloy::signers::{SignerSync, local::PrivateKeySigner};
    use hm_types::ObservedFill;

    struct Setup {
        keys: Vec<PrivateKeySigner>,
        origin: Origin,
        committee: Committee,
        request: AttestRequest,
    }

    fn setup() -> Setup {
        let mut keys: Vec<_> = (0..3).map(|_| PrivateKeySigner::random()).collect();
        keys.sort_by_key(PrivateKeySigner::address);
        let signers = keys.iter().map(PrivateKeySigner::address).collect();
        Setup {
            keys,
            origin: Origin {
                chain_id: 31337,
                escrow: Address::repeat_byte(1),
                verifier: Address::repeat_byte(2),
            },
            committee: Committee {
                signers,
                threshold: 2,
            },
            request: AttestRequest {
                intent_id: B256::repeat_byte(7),
                solver: Address::repeat_byte(8),
                destination_domain: 1001,
            },
        }
    }

    impl Setup {
        fn sign(&self, key: &PrivateKeySigner, amount: u64) -> Attestation {
            let fill = ObservedFill {
                intent_id: self.request.intent_id,
                tx_ref: B256::ZERO,
                output_token: B256::ZERO,
                output_amount: amount,
                recipient: B256::ZERO,
                solver: self.request.solver,
                timestamp: 1,
            }
            .into_fill(self.origin.escrow, 1001);
            Attestation {
                signature: key.sign_hash_sync(&self.origin.fill_digest(&fill)).unwrap(),
                signer: key.address(),
                fill,
            }
        }

        fn find(&self, attestations: Vec<Attestation>) -> Option<Quorum> {
            find_quorum(attestations, &self.origin, &self.committee, &self.request)
        }
    }

    #[test]
    fn sorts_signers_and_sends_no_more_than_needed() {
        let s = setup();
        let [a, b, c] = [0, 1, 2].map(|i| s.sign(&s.keys[i], 5));
        let quorum = s.find(vec![c, b.clone(), a.clone()]).unwrap();
        let expected = [a, b].map(|x| Bytes::from(x.signature.as_bytes().to_vec()));
        assert_eq!(quorum.signatures, expected);
    }

    #[test]
    fn a_lying_minority_neither_settles_nor_blocks() {
        let s = setup();
        let honest = [s.sign(&s.keys[0], 5), s.sign(&s.keys[1], 5)];
        let liar = s.sign(&s.keys[2], 9);
        assert_eq!(s.find(vec![liar.clone(), honest[0].clone()]), None);
        let quorum = s
            .find(vec![liar, honest[0].clone(), honest[1].clone()])
            .unwrap();
        assert_eq!(quorum.fill.outputAmount, 5);
    }

    #[test]
    fn repeated_foreign_and_forged_attestations_do_not_count() {
        let s = setup();
        let good = s.sign(&s.keys[0], 5);
        assert_eq!(s.find(vec![good.clone(), good.clone()]), None);

        let outsider = s.sign(&PrivateKeySigner::random(), 5);
        assert_eq!(s.find(vec![good.clone(), outsider.clone()]), None);

        // An outsider's signature under a member's name.
        let forged = Attestation {
            signer: s.keys[1].address(),
            ..outsider
        };
        assert_eq!(s.find(vec![good.clone(), forged]), None);

        // A valid signature about another intent.
        let mut other = s.sign(&s.keys[1], 5);
        other.fill.intentId = B256::repeat_byte(9);
        other.signature = s.keys[1]
            .sign_hash_sync(&s.origin.fill_digest(&other.fill))
            .unwrap();
        assert_eq!(s.find(vec![good, other]), None);
    }
}
