# Contributing to SwiftLoad

Thank you for your interest in contributing to SwiftLoad! This document provides guidelines and instructions for contributing.

## Table of Contents

- [Code of Conduct](#code-of-conduct)
- [Getting Started](#getting-started)
- [Development Workflow](#development-workflow)
- [Coding Standards](#coding-standards)
- [Commit Messages](#commit-messages)
- [Pull Request Process](#pull-request-process)

## Code of Conduct

Please be respectful and constructive in all interactions. Our community is built on mutual respect and collaboration.

## Getting Started

### Prerequisites

- Rust 1.70 or later
- Cargo
- A code editor (VS Code recommended)
- Git

### Setting Up Your Development Environment

1. Fork the repository on GitHub
2. Clone your fork:
```bash
git clone https://github.com/YOUR_USERNAME/swiftload.git
cd swiftload
```

3. Create a new branch for your changes:
```bash
git checkout -b feature/amazing-feature
```

4. Install dependencies:
```bash
cargo build
```

5. Run tests:
```bash
cargo test
```

6. Run the application:
```bash
cargo run
```

## Development Workflow

### Branch Naming

- `feature/` - New features
- `fix/` - Bug fixes
- `docs/` - Documentation updates
- `refactor/` - Code refactoring
- `test/` - Test improvements
- `chore/` - Maintenance tasks

### Making Changes

1. Make your changes in the appropriate files
2. Write tests for new functionality
3. Ensure all tests pass:
```bash
cargo test
```

4. Format your code:
```bash
cargo fmt
```

5. Run linter:
```bash
cargo clippy
```

6. Build the project:
```bash
cargo build --release
```

### Commit Messages

Follow conventional commits format:

```
<type>(<scope>): <subject>

<body>

<footer>
```

**Types:**
- `feat`: New feature
- `fix`: Bug fix
- `docs`: Documentation changes
- `style`: Code style changes (formatting, etc.)
- `refactor`: Code refactoring
- `test`: Adding or updating tests
- `chore`: Maintenance tasks

**Examples:**
```
feat(download): add bandwidth limiting per queue

Add ability to set download speed limits for each queue independently.

Closes #123
```

```
fix(ui): resolve progress bar rendering issue

Progress bars now display correctly when downloads are paused.
```

## Pull Request Process

### Before Submitting

1. Ensure all tests pass
2. Update documentation if needed
3. Run `cargo clippy` and fix any warnings
4. Format code with `cargo fmt`
5. Check your branch is up to date:
```bash
git fetch origin
git rebase origin/main
```

### Creating a Pull Request

1. Push your changes:
```bash
git push origin feature/amazing-feature
```

2. Go to the GitHub repository and create a pull request
3. Fill in the PR template:
   - **Title**: Clear and concise description
   - **Description**: Detailed explanation of changes
   - **Test Plan**: How you tested your changes
   - **Related Issues**: Link to any related issues
   - **Screenshots**: If UI changes, include screenshots

### Review Process

1. Wait for review from maintainers
2. Address feedback and update your PR
3. Continue iteration until approved
4. Once approved, your PR will be merged

### Post-Merge

1. Update your local branch:
```bash
git checkout main
git pull origin main
git branch -D feature/amazing-feature
```

## Coding Standards

### Rust Style Guide

Follow the official [Rust Style Guide](https://doc.rust-lang.org/style-guide/):

1. Use `cargo fmt` for formatting
2. Use `cargo clippy` for linting
3. Use descriptive variable and function names
4. Write clear comments for complex logic
5. Follow the ownership and borrowing rules

### UI/UX Guidelines

- Follow Apple's Human Interface Guidelines
- Maintain consistency with the Calm Velocity design system
- Ensure accessibility (keyboard navigation, screen reader support)
- Use appropriate contrast ratios
- Follow the design tokens defined in `swiftload.slint`

### Testing

1. Write unit tests for new functionality
2. Test edge cases
3. Ensure tests cover both happy and sad paths
4. Keep tests fast and focused

## Getting Help

- **Documentation**: Check our [docs](https://docs.swiftload.dev)
- **Discord**: Join our [Discord server](https://discord.gg/swiftload)
- **GitHub Issues**: [Open an issue](https://github.com/swiftload/swiftload/issues)
- **Discussions**: [Join discussions](https://github.com/swiftload/swiftload/discussions)

## Additional Resources

- [Rust Documentation](https://doc.rust-lang.org/book/)
- [Slint Documentation](https://slint-ui.com/)
- [Apple HIG](https://developer.apple.com/design/human-interface-guidelines/)
- [Conventional Commits](https://www.conventionalcommits.org/)

## License

By contributing to SwiftLoad, you agree that your contributions will be licensed under the MIT License.
