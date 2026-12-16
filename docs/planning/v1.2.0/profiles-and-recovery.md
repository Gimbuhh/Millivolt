# Profiles and recovery · M9

[Planning index](README.md) · [Profile management](specification.md#10-profile-management)

| Feature | Plan |
|---|---|
| Improve stability for all eligible profiles | Yes |
| Symptom-guided adjustments | Yes |
| Preserve original profiles | Yes |
| Goal-aware stability optimization | Yes |
| Local incident history | Yes |
| Recognize incidents that also happen at Stock | Yes |
| Temporary suspension after a qualifying driver reset | Yes |
| Retain existing Safe Mode trip rule initially | Yes |
| Exit Safe Mode at Stock by default | Yes |
| Profile-specific protection | Yes |
| Remember previously verified configurations | Yes |
| Service-owned protection for abandoned tests | Yes, subject to architecture validation |
| Imported profile compatibility checks | Yes |
| Driver and hardware change awareness | Yes |
| Bounded Auto-tune recovery budget | Yes |
| Automatically modify everyday profiles | No |
| Automatically launch additional tests | No |
| Automatically restore another undervolt after failure | No |
| Additional invasive monitoring | No |

## State transitions

- Distinguish the saved everyday choice, active settings confirmed by read-back, and next sign-in behavior. Preserve all three distinctions when Undervolt is off.
- A qualifying reset during everyday use can temporarily suspend reapplication. Distinguish a reset incident from ordinary device arrival or a driver update. Preserve the existing Safe Mode trip rule initially. Test incidents stay outside everyday crash counters.
- Review service-owned cleanup for abandoned temporary trials before implementation. This changes current recovery responsibilities and needs an architecture decision. Respect explicit external changes and manual resets. Never apply an alternative undervolt automatically.
- End failed Improve stability attempts at confirmed Stock unless an external change takes precedence. If read-back fails, report unknown state and block automatic tuning. Leaving Safe Mode keeps automatic application paused.
- Record local evidence by profile revision, including incidents at Stock. Treat symptoms as hypotheses. Test a copy, preserve the original, record what changed and require explicit adoption.
- Resume only on request after compatibility checks. Keep completed results, skip interrupted evidence and bound retries. A stale checkpoint cannot authorize an apply.
- Import files as untrusted input. Preview conflicts and validate settings against the receiving GPU. Require local verification before everyday adoption of imported Auto-tuned profiles. Never transfer automatic application, protective state or credentials through backups.
