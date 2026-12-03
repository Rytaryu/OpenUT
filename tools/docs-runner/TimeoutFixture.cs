using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;

namespace OpenUT.DocsRunner.Tests
{
    // Prepared before the timed run; never used by the docs runner itself.
    internal static class TimeoutFixture
    {
        private static void Record(string state, string name, string value)
        {
            File.WriteAllText(Path.Combine(state, name), value);
        }

        private static int Main(string[] args)
        {
            if (args.Length == 4 && args[0] == "--child")
            {
                try
                {
                    string state = Encoding.UTF8.GetString(Convert.FromBase64String(args[1]));
                    using (var parent = Process.GetProcessById(Int32.Parse(args[2])))
                    {
                        // Keep the original process handle, not just a reusable PID.
                        if (parent.StartTime.ToUniversalTime().Ticks != Int64.Parse(args[3]) ||
                            parent.Handle == IntPtr.Zero) return 1;
                        Record(state, "descendant.ready", "True");
                        parent.WaitForExit();
                        if (parent.ExitCode != 0) return 1;
                    }
                    Record(state, "launcher.exited", "True");
                    Thread.Sleep(90000);
                    return 0;
                }
                catch { return 1; }
            }
            if (args.Length < 1 || args.Length > 2) return 2;
            if (args.Length == 2 && args[1] != "--probe" && args[1] != "--fail-after-ready") return 2;
            string directory = args[0];
            bool probe = args.Length == 2 && args[1] == "--probe";
            bool failAfterReady = args.Length == 2 && args[1] == "--fail-after-ready";
            string stage = "entered";
            Process child = null;
            bool ready = false;
            try
            {
                Record(directory, "timeout.stage", stage);
                var start = new ProcessStartInfo();
                using (var current = Process.GetCurrentProcess())
                {
                    start.FileName = current.MainModule.FileName;
                    start.Arguments = "--child " + Convert.ToBase64String(Encoding.UTF8.GetBytes(directory)) +
                        " " + current.Id + " " + current.StartTime.ToUniversalTime().Ticks;
                }
                start.UseShellExecute = false;
                start.CreateNoWindow = true;
                stage = "starting";
                Record(directory, "timeout.stage", stage);
                child = Process.Start(start);
                stage = "publishing-pid";
                Record(directory, "timeout.stage", stage);
                if (child == null) throw new InvalidOperationException();
                Record(directory, "descendant.pid", child.Id.ToString());
                stage = "pid-written";
                Record(directory, "timeout.stage", stage);
                if (child.WaitForExit(300)) return 1;
                stage = "publishing-identity";
                Record(directory, "timeout.stage", stage);
                string identity = Path.Combine(directory, "descendant.identity");
                File.WriteAllLines(identity + ".tmp", new[] {
                    child.Id.ToString(), child.StartTime.ToUniversalTime().Ticks.ToString()
                });
                File.Move(identity + ".tmp", identity);
                stage = "identity-written";
                Record(directory, "timeout.stage", stage);
                stage = "checking-lock";
                Record(directory, "timeout.stage", stage);
                bool locked;
                try
                {
                    using (File.Open(Path.Combine(directory, "runner.lock"),
                        FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None)) { }
                    locked = false;
                }
                catch (IOException) { locked = true; }
                Record(directory, "launcher.locked", locked.ToString());
                stage = "lock-checked";
                Record(directory, "timeout.stage", stage);
                stage = "waiting-child";
                Record(directory, "timeout.stage", stage);
                while (!File.Exists(Path.Combine(directory, "descendant.ready")))
                {
                    if (child.WaitForExit(25)) return 1;
                }
                ready = true;
                stage = failAfterReady ? "forced-failure" : probe ? "probe-complete" : "launcher-exiting";
                Record(directory, "timeout.stage", stage);
                return failAfterReady ? 7 : 0;
            }
            catch
            {
                // Never print exceptions, arguments or environment values.
                try { Record(directory, "timeout.stage", stage + "-failed"); } catch { }
                return 1;
            }
            finally
            {
                if (child != null)
                {
                    // The main test leaves a live child for the job's timeout;
                    // probes and setup failures stop their child before returning.
                    if (probe || !ready)
                    {
                        try { if (!child.HasExited) { child.Kill(); child.WaitForExit(5000); } } catch { }
                    }
                    child.Dispose();
                }
            }
        }
    }
}
