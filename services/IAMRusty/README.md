# IAM Service

A modular Identity and Access Management (IAM) microservice implemented in Rust using hexagonal architecture.

## Architecture

The IAM service is built using a hexagonal/ports and adapters architecture with four layers:

1. **Domain Layer**: Core business logic and entities
2. **Application Layer**: Use cases and business flows
3. **Infrastructure Layer**: Implementation of domain interfaces
4. **HTTP Layer**: REST API endpoints and request/response handling

## Features

- Browser authentication using email and password or GitHub, with optional local TOTP
- [Work sign-in](../../docs/functional/work-sign-in.md) with distinct login,
  signup, account linking and administrator test operations
- [Account-bound password verifiers](../../docs/contracts/password-verifier.md)
  using Argon2id and an independent HMAC authority
- **GitHub linking**: An authenticated browser can attach GitHub to its existing account
- Opaque browser sessions with per-request key proofs, and public keys for the IAM signing registry
- **Email addresses are managed in a separate table**; users can have multiple emails, but only one is primary
- User profile endpoints always return the primary email (if available)
- Modular and extensible architecture
- Read/write repository pattern for database scalability
- Database connection pool with read replica support
- Flexible configuration system
- SeaORM-based database migrations and entity generation

## Documentation

- [Email and password authentication](docs/EMAIL_PASSWORD_AUTH_GUIDE.md):
  browser signup, sign-in, verifier rotation and account recovery
- **[Database Configuration Guide](docs/DATABASE_CONFIGURATION.md)**: Comprehensive guide to the new structured database configuration, random port feature, and caching mechanisms
- **[Database fixtures](docs/FIXTURES_GUIDE.md#database-fixtures)**: Test users and related entities
- **[Fixtures Guide](docs/FIXTURES_GUIDE.md)**: Test fixtures and utilities
- **[HTTPS Setup](docs/HTTPS_SETUP.md)**: TLS/HTTPS configuration guide

## Configuration

Start with the [service example](config/example.toml) and the
[configuration schema](configuration/src/lib.rs). The IAM loader uses the
`IAM_` prefix and `__` between nested keys. Keep private credentials outside
the checkout. Use the same password authority configuration for the monolith.

1. Select `[password_verifier]` with `profile = "standard"`. Supply the
   independent OpenBao Transit origin, private CA, restricted token file,
   `key_id`, current `version`, `tls_group = "X25519MLKEM768"` and two
   workers. See the [operator inputs](../../docs/contracts/password-verifier.md#operator-inputs)
   for the exact files and environment variables for each runtime.
2. Allocate 512 MiB per concurrent Argon2id operation plus service overhead.
   The two-worker profile has no waiting queue. Keep the `iam-password` HMAC
   key separate from project wrapping, signing, browser and factor credentials.
   Follow the [rotation procedure](../../docs/contracts/password-verifier.md#rotation-and-retirement)
   before changing the version or authorizing its predecessor.
3. Use the [gateway browser session](../../docs/adr/0417-browser-only-platform-user-access.md)
   for platform accounts. Configure `[[idp.connectors]]` with matching
   [OAuthConnect registrations](../../docs/services/oauth-connect.md).
   Vendor client secrets belong to the connector. For enterprise accounts
   see [work sign-in and managed access](../../docs/guides/enterprise-setup.md#connect-a-company-directory).

## LocalStack Integration

The IAM service integrates with LocalStack for local AWS SQS development and testing.

### Starting LocalStack

```bash
docker-compose up -d localstack
```

### LocalStack Configuration

LocalStack is configured to provide:
- **SQS Service**: Available on `localhost:4566`
- **Default Queue**: `user-events`
- **Credentials**: `test` / `test` (for local development)
- **Region**: `us-east-1`

### Testing LocalStack

Check if LocalStack is running:
```bash
# Check container status
docker-compose ps

# Check LocalStack health
docker-compose logs localstack

# Test SQS endpoint (if AWS CLI is installed)
aws --endpoint-url=http://localhost:4566 sqs list-queues
```

### Platform-Specific Notes

- **Windows**: Uses `docker-compose.windows.yml` which removes volume mounts that can cause issues on Windows
- **Linux**: Uses `docker-compose.linux.yml` with Docker socket mounting for advanced features
- **Cross-platform**: Uses `docker-compose.simple.yml` for maximum compatibility without persistent storage

## Database Management

The service uses SeaORM for database operations with automatic migrations and entity generation.

### Database Setup

1. **Start PostgreSQL** (using Docker Compose):
   ```bash
   docker-compose up postgres -d
   ```

2. **Create Database** (if not using Docker Compose):
   ```bash
   createdb iam
   ```

### Database Migrations

The service includes a comprehensive migration system for schema management:

#### Running Migrations

```bash
# Run all pending migrations
cd migration
cargo run -- up

# Or run with specific database URL
cargo run -- up -u postgres://postgres:postgres@localhost:5432/iam

# Check migration status
cargo run -- status

# Rollback last migration
cargo run -- down
```

#### Creating New Migrations

```bash
# Install SeaORM CLI (if not already installed)
cargo install sea-orm-cli

# Create a new migration
sea-orm-cli migrate generate create_new_table

# The migration file will be created in migration/src/
# Edit the generated file to define your schema changes
```

#### Database Schema

The current schema includes:

- **users**: User profiles (provider-agnostic)
  - `id` (UUID, primary key)
  - `username`
  - `avatar_url`
  - `created_at`, `updated_at`

- **user_emails**: Email addresses for users
  - `id` (UUID, primary key)
  - `user_id` (UUID, foreign key to users)
  - `email` (String, unique)
  - `is_primary` (bool)
  - `is_verified` (bool)
  - `created_at`, `updated_at`

- **provider_tokens**: OAuth tokens for external API access
  - `id` (auto-increment primary key)
  - `user_id` (foreign key to users)
  - `provider` (github, gitlab, etc.)
  - `provider_user_id` (String, unique per provider)
  - `access_token`, `refresh_token`, `expires_in`
  - `created_at`, `updated_at`

- **iam_browser_states** and **iam_browser_session_admission**: browser
  transactions and current session admission, including reference hashes,
  account epochs and public keys. See the [schema](migration/src/m20261205_000001_browser_sessions.rs)
  and [retired platform-user token routes](../../docs/contracts/platform-user-auth-retirement.md).

### Entity Generation

Entities are automatically generated from the database schema:

```bash
# Generate entities from current database schema
sea-orm-cli generate entity \
  --database-url postgres://postgres:postgres@localhost:5432/iam \
  --output-dir infra/src/repository/entity

# This will create/update:
# - infra/src/repository/entity/users.rs
# - infra/src/repository/entity/provider_tokens.rs
# - infra/src/repository/entity/refresh_tokens.rs
# - infra/src/repository/entity/mod.rs
# - infra/src/repository/entity/prelude.rs
```

## Database Read/Write Split

Use the [database configuration guide](docs/DATABASE_CONFIGURATION.md)
for replica settings. Password and factor decisions require the
[authoritative writer](../../docs/adr/0315-password-totp-writer-authority.md).
An old replica view cannot authorize a verifier replacement after a reset
or a competing credential change.

## User Model and OAuth Flow

- Users are provider-agnostic and can link multiple OAuth2 providers to a single account.
- Email addresses are managed in a separate entity (`user_emails`).
- The `email` field in user responses always returns the user's primary email (if available).
- Users can have multiple emails, but only one is primary.
- Browser sign-in and account linking support GitHub.

### OAuth Flow Behavior

The browser starts GitHub sign-in at `/api/browser/github/start` or registration
at `/api/browser/github/signup/start`. The callback consumes the matching signed
state and browser-bound transaction. The originating browser then completes
the operation with its key proof. An existing account can start linking at
`/api/browser/github/link/start` and confirm the provider details before the link
is persisted.

## Getting Started

### Prerequisites

- Rust 1.70+
- PostgreSQL (for production) or Docker (for development/testing)
- OAuth2 provider credentials (GitHub, GitLab, etc.)

### Quick Start

1. **Configuration**: Set up your environment variables or configuration file (see [Configuration](#configuration) section)

2. **Database Setup**: 
   ```bash
   # Using Docker (recommended for development)
   docker-compose up postgres -d
   
   # Run migrations
   cd migration && cargo run -- up
   ```

3. **Start the service**:
   ```bash
   cargo run
   ```

4. **Test OAuth integration**:
   ```bash
   # Modern way (recommended)
   just test-integration          # Using just
   cargo make test-integration    # Using cargo-make
   
   # Traditional way  
   cargo test --test integration_auth_oauth_flow
   ```

## 🧪 Testing

The IAM service includes comprehensive testing infrastructure with both unit and integration tests.

### Test Database System

The service uses a sophisticated test database system with:

- **Single Container**: One PostgreSQL testcontainer shared across all tests for performance
- **Table Truncation**: Automatic cleanup between tests for isolation
- **Unparallelizable Tests**: Uses `serial_test` to prevent race conditions
- **Automatic Cleanup**: Container cleanup on test completion with multiple safety mechanisms

#### Quick Test Database Usage

```rust
mod common;

use common::TestFixture;
use serial_test::serial;

#[tokio::test]
#[serial]  // Required for unparallelizable tests
async fn test_your_feature() {
    // Create test fixture - starts container, runs migrations, cleans tables
    let fixture = TestFixture::new().await.expect("Failed to create test fixture");
    
    // Get database connection and configuration
    let db = _fixture.db();
    let config = fixture.config();
    
    // Your test logic here...
    
    // Cleanup happens automatically when fixture is dropped
}
```

### Fixture System

The service includes a modular fixture system for mocking external services:

- **GitHub Fixtures**: Mock GitHub OAuth and API endpoints
- **GitLab Fixtures**: Mock GitLab OAuth and API endpoints
- **Fluent API**: Easy-to-use builder pattern for test data
- **Wiremock Integration**: Shared mock server for performance
- **Automatic Cleanup**: Mocks are automatically reset between tests for perfect isolation

#### Quick Fixture Usage

```rust
use tests::fixtures::GitHubFixtures;

#[tokio::test]
async fn test_github_oauth() {
    let github = GitHubFixtures::service().await;
    
    // Setup successful OAuth flow
    github.setup_successful_token_exchange().await;
    github.setup_successful_user_profile_arthur().await;
    
    // Your test logic here...
}
```

### Running Tests

```bash
# Run all tests with automatic cleanup
just test

# Run specific test types
just test-unit                  # Unit tests only
just test-integration          # Database integration tests
just test-fixtures             # Fixture tests

# Run browser authentication integration tests with owned cleanup
just test-auth

# Check container status
just check-containers

# Manual cleanup if needed
just cleanup-containers
```

For detailed testing documentation, see:
- [Database fixtures](docs/FIXTURES_GUIDE.md#database-fixtures) - Test account setup
- [Fixtures Guide](docs/FIXTURES_GUIDE.md) - External service mocking system

### OAuth Integration Tests

The service includes comprehensive OAuth integration tests that validate:

- **Browser OAuth starts**: GitHub authorization URL, provider validation, transaction binding
- **OAuth callbacks and browser completion**: signup, sign-in, linking, and refusal paths
- **Security Features**: State parameter integrity, tamper resistance, nonce validation
- **Performance**: Concurrent flows, database cleanup efficiency

These native tests use real IAM and PostgreSQL with an outbound connector
fixture. The hosted Chromium campaign also verifies the deployed gateway.

## API Documentation

See [the OpenAPI contract](openspecs.yaml) for browser and internal routes.
See [ADR-0418](../../docs/adr/0418-retire-platform-user-bearer-authentication.md)
for the retired platform-user protocol and the credential paths retained by IAM.

## Development

### Project Structure

```
├── domain/           # Core business logic and entities
├── application/      # Use cases and business flows  
├── infra/           # Infrastructure implementations
├── http/            # HTTP layer (Axum web server)
├── migration/       # Database migrations
├── config/          # Configuration files
└── target/          # Build output
```

### Adding New Features

1. **Add domain entities** in `domain/src/entity/`
2. **Define use cases** in `application/src/usecase/`
3. **Implement repositories** in `infra/src/repository/`
4. **Add HTTP handlers** in `http/src/handlers/`
5. **Create migrations** for schema changes
6. **Regenerate entities** after schema changes

### Key Dependencies

- **base64**: For OAuth state parameter encoding/decoding
- **serde**: JSON serialization for OAuth state management
- **thiserror**: Structured error handling for use cases
- **async-trait**: Async trait support for use case interfaces
- **uuid**: User ID handling and state nonce generation

### Database Workflow

1. **Schema changes**: Create migration files
2. **Run migrations**: `cd migration && cargo run -- up`
3. **Regenerate entities**: `sea-orm-cli generate entity`
4. **Update repository code** if needed
5. **Test changes**: `cargo test`
