module.exports = {
  testDir: '.',
  timeout: 45000,
  fullyParallel: true,
  workers: 2,
  reporter: 'list',
  use: { viewport: { width: 1024, height: 680 }, trace: 'retain-on-failure' },
};
