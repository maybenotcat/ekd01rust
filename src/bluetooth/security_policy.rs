//! Controller-independent requirements for software LE Secure Connections.
//! Runtime LE Rand responses are checked separately; command masks are advisory
//! on the MT2502 ROM/patch combination and do not prove command availability.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecurityPrerequisiteError {
    CommandMask,
    FeatureMask,
    EncryptionUnavailable,
    RandomResponse,
}

pub fn check_controller(commands: &[u8], features: &[u8]) -> Result<(), SecurityPrerequisiteError> {
    if commands.len() != 64 {
        return Err(SecurityPrerequisiteError::CommandMask);
    }
    if features.len() != 8 {
        return Err(SecurityPrerequisiteError::FeatureMask);
    }
    if features[0] & 1 == 0 {
        return Err(SecurityPrerequisiteError::EncryptionUnavailable);
    }
    // This controller successfully executes LE Rand while reporting its command
    // bit clear. Do not infer RNG or LTK command failure from this mask. Actual
    // RNG commands must pass before startup, and Trouble handles LTK command
    // failures during pairing without granting unauthenticated access.
    Ok(())
}

/// Reject obvious stuck RNG responses without logging secret random material.
/// Passing this check does not establish an entropy estimate or RNG certification.
pub fn check_random_sample(
    previous: Option<&[u8; 8]>,
    sample: &[u8],
) -> Result<(), SecurityPrerequisiteError> {
    if sample.len() != 8
        || sample.iter().all(|&b| b == 0)
        || sample.iter().all(|&b| b == 255)
        || previous.is_some_and(|p| sample == p)
    {
        return Err(SecurityPrerequisiteError::RandomResponse);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ble40_encryption_and_rng_are_sufficient_without_p256_or_privacy_commands() {
        let mut commands = [0; 64];
        commands[27] = 0x80;
        commands[28] = 0x06;
        let mut features = [0; 8];
        features[0] = 1;
        assert_eq!(check_controller(&commands, &features), Ok(()));
        assert_eq!(
            check_controller(&commands, &[0; 8]),
            Err(SecurityPrerequisiteError::EncryptionUnavailable)
        );
        assert_eq!(
            check_controller(&commands[..63], &features),
            Err(SecurityPrerequisiteError::CommandMask)
        );
        assert_eq!(
            check_controller(&commands, &features[..7]),
            Err(SecurityPrerequisiteError::FeatureMask)
        );
    }

    #[test]
    fn incomplete_command_mask_does_not_override_runtime_command_results() {
        // MT2502 executes 0x2018 even when octet 27 bit 7 is clear.
        let commands = [0; 64];
        let mut features = [0; 8];
        features[0] = 1;
        assert_eq!(check_controller(&commands, &features), Ok(()));
        assert!(check_random_sample(None, &[1, 2, 3, 4, 5, 6, 7, 8]).is_ok());
        assert_eq!(
            check_random_sample(None, &[0; 8]),
            Err(SecurityPrerequisiteError::RandomResponse)
        );
    }

    #[test]
    fn random_health_check_rejects_stuck_short_or_repeated_outputs() {
        let first = [1, 2, 3, 4, 5, 6, 7, 8];
        let second = [2, 3, 4, 5, 6, 7, 8, 9];
        assert!(check_random_sample(None, &first).is_ok());
        assert!(check_random_sample(Some(&first), &second).is_ok());
        for invalid in [&first[..7], &[0; 8], &[255; 8], &first] {
            assert_eq!(
                check_random_sample(Some(&first), invalid),
                Err(SecurityPrerequisiteError::RandomResponse)
            );
        }
    }
}
