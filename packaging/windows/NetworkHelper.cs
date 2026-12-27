// This optional service publishes two read-only bits to desktop sessions.
// It does not accept commands, read client configuration or start user processes.
using System;
using System.Net.NetworkInformation;
using System.Security.AccessControl;
using System.Security.Principal;
using System.ServiceProcess;
using System.Threading;

[assembly: System.Reflection.AssemblyTitle("远联系统助手")]
[assembly: System.Reflection.AssemblyProduct("远联")]

sealed class NetworkHelper : ServiceBase
{
    private readonly object gate = new object();
    private EventWaitHandle network;
    private EventWaitHandle resume;
    private Timer timer;
    private DateTime resumeUntil;
    private string prefix = @"Global\YuanLian.";

    private NetworkHelper()
    {
        ServiceName = "YuanLianNetwork";
        CanHandlePowerEvent = true;
        CanShutdown = true;
        AutoLog = false;
    }

    private EventWaitHandle CreateSignal(string name)
    {
        var acl = new EventWaitHandleSecurity();
        acl.AddAccessRule(new EventWaitHandleAccessRule(
            WindowsIdentity.GetCurrent().User, EventWaitHandleRights.FullControl, AccessControlType.Allow));
        acl.AddAccessRule(new EventWaitHandleAccessRule(
            new SecurityIdentifier(WellKnownSidType.AuthenticatedUserSid, null),
            EventWaitHandleRights.Synchronize, AccessControlType.Allow));
        bool created;
        var signal = new EventWaitHandle(false, EventResetMode.ManualReset, prefix + name + ".v1", out created, acl);
        if (!created)
        {
            signal.Dispose();
            throw new InvalidOperationException("Signal already exists");
        }
        return signal;
    }

    protected override void OnStart(string[] args)
    {
        network = CreateSignal("Network");
        resume = CreateSignal("Resume");
        timer = new Timer(Refresh, null, 0, 2000);
    }

    private void Refresh(object state)
    {
        lock (gate)
        {
            if (network == null) return;
            try
            {
                if (NetworkInterface.GetIsNetworkAvailable()) network.Set();
                else network.Reset();
            }
            catch (NetworkInformationException) { network.Reset(); }
            if (DateTime.UtcNow >= resumeUntil) resume.Reset();
        }
    }

    protected override bool OnPowerEvent(PowerBroadcastStatus status)
    {
        if (status == PowerBroadcastStatus.ResumeAutomatic || status == PowerBroadcastStatus.ResumeSuspend)
        {
            lock (gate)
            {
                resumeUntil = DateTime.UtcNow.AddSeconds(8);
                if (resume != null) resume.Set();
            }
        }
        return true;
    }

    protected override void OnStop()
    {
        lock (gate)
        {
            if (timer != null) timer.Dispose();
            if (network != null) network.Dispose();
            if (resume != null) resume.Dispose();
            network = resume = null;
        }
    }
    protected override void OnShutdown() { OnStop(); }

    public static int Main(string[] args)
    {
        using (var helper = new NetworkHelper())
        {
            if (args.Length == 1 && args[0] == "--self-test")
            {
                helper.prefix = @"Local\YuanLian.Test." + Guid.NewGuid() + ".";
                helper.OnStart(args);
                try
                {
                    helper.Refresh(null);
                    if (helper.resume.WaitOne(0)) return 1;
                    helper.OnPowerEvent(PowerBroadcastStatus.ResumeAutomatic);
                    using (var reader = EventWaitHandle.OpenExisting(helper.prefix + "Resume.v1", EventWaitHandleRights.Synchronize))
                        return reader.WaitOne(0) ? 0 : 2;
                }
                finally { helper.OnStop(); }
            }
            ServiceBase.Run(helper);
            return 0;
        }
    }
}
