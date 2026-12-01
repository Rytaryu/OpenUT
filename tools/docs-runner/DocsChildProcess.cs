using System;
using System.Collections;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Microsoft.Win32.SafeHandles;

namespace OpenUT.DocsRunner
{
    public static class ChildProcess
    {
        private const uint KillOnJobClose = 0x2000;
        private const int BasicAccountingInformation = 1;
        private const int BasicProcessIdList = 3;
        private const int ExtendedLimitInformation = 9;
        private const uint ProcessTerminate = 0x1;
        private const uint ProcessQueryLimitedInformation = 0x1000;
        private const uint Synchronize = 0x100000;
        private const uint UseStandardHandles = 0x100;
        private const uint ExtendedStartupInfoPresent = 0x80000;
        private const uint CreateUnicodeEnvironment = 0x400;
        private const uint CreateNoWindow = 0x08000000;
        private const int HandleListAttribute = 0x20002;
        private const int JobListAttribute = 0x2000D;
        private const int PollMs = 50;
        private const int TimeoutExitCode = 124;

        public static int Run(string executable, string arguments, string directory,
            IDictionary environment, int timeoutMs)
        {
            using (var job = CreateJobObject(IntPtr.Zero, null))
            {
                if (job.IsInvalid) throw NativeFailure("CreateJobObject");
                var limits = new JobLimits();
                limits.Basic.LimitFlags = KillOnJobClose;
                if (!SetInformationJobObject(job, ExtendedLimitInformation, ref limits,
                    Marshal.SizeOf(typeof(JobLimits)))) throw NativeFailure("SetInformationJobObject");

                ProcessInformation process = Start(job, executable, arguments, directory, environment);
                CloseHandle(process.Thread);
                IntPtr root = process.Process;
                try
                {
                    var clock = Stopwatch.StartNew();
                    uint exitCode = 0;
                    for (;;)
                    {
                        // The root can exit first. Release its handles, since
                        // outstanding references may keep it in job accounting.
                        if (root != IntPtr.Zero && WaitForSingleObject(root, 0) == 0)
                        {
                            if (!GetExitCodeProcess(root, out exitCode)) throw NativeFailure("GetExitCodeProcess");
                            CloseHandle(root);
                            root = IntPtr.Zero;
                        }
                        if (root == IntPtr.Zero && ActiveProcesses(job) == 0)
                            return unchecked((int)exitCode);

                        long remaining = timeoutMs - clock.ElapsedMilliseconds;
                        if (remaining <= 0) return TimeoutExitCode;
                        Thread.Sleep((int)Math.Min(PollMs, remaining));
                    }
                }
                finally
                {
                    if (root != IntPtr.Zero)
                    {
                        StopAndWait(root);
                        CloseHandle(root);
                    }
                    // Keep checking membership after each batch: descendants
                    // can spawn other members before they are stopped.
                    int active;
                    while ((active = ActiveProcesses(job)) != 0)
                    {
                        if (active > 0) StopMembers(job, active);
                        Thread.Sleep(PollMs);
                    }
                }
            }
        }

        private static ProcessInformation Start(SafeFileHandle job, string executable,
            string arguments, string directory, IDictionary environment)
        {
            var security = new SecurityAttributes();
            security.Size = Marshal.SizeOf(typeof(SecurityAttributes));
            security.Inherit = true;
            // One inheritable NUL handle provides both EOF on stdin and silent
            // output. The handle list excludes the job and the runner's lock.
            using (var discard = CreateFile("NUL", 0xC0000000, 3, ref security, 3, 0x80, IntPtr.Zero))
            {
                if (discard.IsInvalid) throw NativeFailure("CreateFile(NUL)");
                var startup = new StartupInfoEx();
                startup.Info.Size = Marshal.SizeOf(typeof(StartupInfoEx));
                startup.Info.Flags = UseStandardHandles;
                startup.Info.StdIn = startup.Info.StdOut = startup.Info.StdErr = discard.DangerousGetHandle();
                IntPtr bytes = IntPtr.Zero;
                InitializeProcThreadAttributeList(IntPtr.Zero, 2, 0, ref bytes);
                if (bytes == IntPtr.Zero) throw NativeFailure("InitializeProcThreadAttributeList(size)");

                IntPtr attributes = IntPtr.Zero;
                IntPtr values = IntPtr.Zero;
                GCHandle block = default(GCHandle);
                ushort[] data = EnvironmentBlock(environment);
                try
                {
                    attributes = Marshal.AllocHGlobal(bytes);
                    if (!InitializeProcThreadAttributeList(attributes, 2, 0, ref bytes))
                        throw NativeFailure("InitializeProcThreadAttributeList");
                    startup.Attributes = attributes;
                    values = Marshal.AllocHGlobal(2 * IntPtr.Size);
                    Marshal.WriteIntPtr(values, job.DangerousGetHandle());
                    Marshal.WriteIntPtr(values, IntPtr.Size, discard.DangerousGetHandle());
                    AddAttribute(attributes, JobListAttribute, values, "UpdateProcThreadAttribute(JobList)");
                    AddAttribute(attributes, HandleListAttribute, IntPtr.Add(values, IntPtr.Size),
                        "UpdateProcThreadAttribute(HandleList)");

                    // Job membership is established by CreateProcess before any
                    // child code can start. The job does not permit breakaway.
                    block = GCHandle.Alloc(data, GCHandleType.Pinned);
                    ProcessInformation process;
                    var commandLine = new StringBuilder("\"" + executable + "\" " + arguments);
                    if (!CreateProcess(executable, commandLine, IntPtr.Zero, IntPtr.Zero, true,
                        ExtendedStartupInfoPresent | CreateUnicodeEnvironment | CreateNoWindow,
                        block.AddrOfPinnedObject(), directory, ref startup, out process))
                        throw NativeFailure("CreateProcess");
                    return process;
                }
                finally
                {
                    Array.Clear(data, 0, data.Length);
                    if (block.IsAllocated) block.Free();
                    if (startup.Attributes != IntPtr.Zero) DeleteProcThreadAttributeList(attributes);
                    Marshal.FreeHGlobal(values);
                    Marshal.FreeHGlobal(attributes);
                }
            }
        }

        private static ushort[] EnvironmentBlock(IDictionary environment)
        {
            var sorted = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (DictionaryEntry entry in environment)
                sorted.Add((string)entry.Key, (string)entry.Value);
            // Pin only blittable UTF-16 code units on .NET Framework.
            var data = new List<ushort>();
            foreach (var entry in sorted)
            {
                foreach (char unit in entry.Key) data.Add(unit);
                data.Add('=');
                foreach (char unit in entry.Value) data.Add(unit);
                data.Add('\0');
            }
            if (data.Count == 0) data.Add('\0');
            data.Add('\0');
            return data.ToArray();
        }

        private static void AddAttribute(IntPtr attributes, int attribute, IntPtr value, string stage)
        {
            if (!UpdateProcThreadAttribute(attributes, 0, new IntPtr(attribute), value,
                new IntPtr(IntPtr.Size), IntPtr.Zero, IntPtr.Zero)) throw NativeFailure(stage);
        }

        private static Win32Exception NativeFailure(string stage)
        {
            var error = new Win32Exception(Marshal.GetLastWin32Error());
            error.Data["DocsRunnerStage"] = stage;
            return error;
        }

        private static int ActiveProcesses(SafeFileHandle job)
        {
            Accounting totals;
            return QueryAccounting(job, BasicAccountingInformation, out totals,
                Marshal.SizeOf(typeof(Accounting)), IntPtr.Zero) ? checked((int)totals.ActiveProcesses) : -1;
        }

        private static void StopMembers(SafeFileHandle job, int active)
        {
            const int headerSize = 2 * sizeof(uint);
            int size = checked(headerSize + (active + 16) * IntPtr.Size);
            IntPtr list = Marshal.AllocHGlobal(size);
            try
            {
                if (!QueryProcessIds(job, BasicProcessIdList, list, size, IntPtr.Zero)) return;
                int count = Marshal.ReadInt32(list, sizeof(uint));
                for (int index = 0; index < count; index++)
                {
                    IntPtr slot = Marshal.ReadIntPtr(list, headerSize + index * IntPtr.Size);
                    using (var member = OpenProcess(ProcessTerminate | ProcessQueryLimitedInformation |
                        Synchronize, false, unchecked((uint)slot.ToInt64())))
                    {
                        // A PID may have been reused between the query and open.
                        bool belongs;
                        if (!member.IsInvalid && IsProcessInJob(member, job, out belongs) && belongs)
                            StopAndWait(member.DangerousGetHandle());
                    }
                }
            }
            finally { Marshal.FreeHGlobal(list); }
        }

        private static void StopAndWait(IntPtr process)
        {
            // Wait on the process handle itself. Bulk job termination can
            // leave only accounting data before process objects are signaled.
            while (WaitForSingleObject(process, 0) != 0)
            {
                TerminateProcess(process, TimeoutExitCode);
                if (WaitForSingleObject(process, PollMs) == 0) break;
            }
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct SecurityAttributes
        {
            public int Size;
            public IntPtr Descriptor;
            [MarshalAs(UnmanagedType.Bool)] public bool Inherit;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct StartupInfo
        {
            public int Size;
            public IntPtr Reserved, Desktop, Title;
            public uint X, Y, XSize, YSize, XCountChars, YCountChars, FillAttribute, Flags;
            public ushort ShowWindow, ReservedSize;
            public IntPtr ReservedData, StdIn, StdOut, StdErr;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct StartupInfoEx
        {
            public StartupInfo Info;
            public IntPtr Attributes;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct ProcessInformation
        {
            public IntPtr Process, Thread;
            public uint ProcessId, ThreadId;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct BasicLimits
        {
            public long ProcessUserTime, JobUserTime;
            public uint LimitFlags;
            public UIntPtr MinWorkingSet, MaxWorkingSet;
            public uint ActiveProcessLimit;
            public UIntPtr Affinity;
            public uint PriorityClass, SchedulingClass;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct IoCounters
        {
            public ulong ReadOperations, WriteOperations, OtherOperations;
            public ulong ReadBytes, WriteBytes, OtherBytes;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct JobLimits
        {
            public BasicLimits Basic;
            public IoCounters Io;
            public UIntPtr ProcessMemory, JobMemory, PeakProcessMemory, PeakJobMemory;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct Accounting
        {
            public long UserTime, KernelTime, PeriodUserTime, PeriodKernelTime;
            public uint PageFaults, TotalProcesses, ActiveProcesses, TerminatedProcesses;
        }

        [DllImport("kernel32.dll", EntryPoint = "CreateJobObjectW", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        private static extern SafeFileHandle CreateJobObject(IntPtr attributes, string name);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool SetInformationJobObject(SafeFileHandle job, int type, ref JobLimits value, int size);
        [DllImport("kernel32.dll", EntryPoint = "QueryInformationJobObject", SetLastError = true)]
        private static extern bool QueryAccounting(SafeFileHandle job, int type, out Accounting value, int size, IntPtr written);
        [DllImport("kernel32.dll", EntryPoint = "QueryInformationJobObject", SetLastError = true)]
        private static extern bool QueryProcessIds(SafeFileHandle job, int type, IntPtr list, int size, IntPtr written);
        [DllImport("kernel32.dll")]
        private static extern SafeFileHandle OpenProcess(uint access, bool inherit, uint id);
        [DllImport("kernel32.dll")]
        private static extern bool IsProcessInJob(SafeFileHandle process, SafeFileHandle job, out bool belongs);
        [DllImport("kernel32.dll")]
        private static extern bool TerminateProcess(IntPtr process, uint exitCode);
        [DllImport("kernel32.dll", EntryPoint = "CreateFileW", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        private static extern SafeFileHandle CreateFile(string path, uint access, uint share,
            ref SecurityAttributes security, uint disposition, uint flags, IntPtr template);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, uint flags, ref IntPtr size);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute,
            IntPtr value, IntPtr size, IntPtr previous, IntPtr returned);
        [DllImport("kernel32.dll")]
        private static extern void DeleteProcThreadAttributeList(IntPtr list);
        [DllImport("kernel32.dll", EntryPoint = "CreateProcessW", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        private static extern bool CreateProcess(string application, StringBuilder commandLine,
            IntPtr processAttributes, IntPtr threadAttributes, bool inherit, uint flags, IntPtr environment,
            string directory, ref StartupInfoEx startup, out ProcessInformation process);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetExitCodeProcess(IntPtr process, out uint exitCode);
        [DllImport("kernel32.dll")]
        private static extern bool CloseHandle(IntPtr handle);
    }
}
